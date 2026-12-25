"""ADR-117/ADR-118 independent source and fresh SI solid oracle for created fillets and chamfers."""
import copy
import math
from arc_sector_eval import graph_source
from sketch_creation_eval import physical_problems, triangles, volume as mesh_volume

PLATE = (.04, .03, .01)
SIDES = {'+x': (0, 1), '-x': (0, -1), '+y': (1, 1), '-y': (1, -1), 'top': (2, 1), 'bottom': (2, -1)}
STEPS = 4000
# Share of the removed volume that the display mesh may miss; chamfers are flat.
REMOVAL_TOLERANCE = {'fillet': .03, 'chamfer': .001}
SIZES = {'fillet': 'radius', 'chamfer': 'distance'}


def source_problems(document, desired, baseline, cut):
    """One feature and at most one reference were appended; authored source is intact."""
    try:
        current, before = graph_source(document), copy.deepcopy(baseline)
        for data in [current, before]:
            for p in data['parameters']['parameters'].values():
                p.pop('dirty', None)
        for key in before:
            if key not in ['features', 'semantic_refs'] and current.get(key) != before[key]:
                return [f'{cut} creation changed {key} source']
        nodes = current['features']['feature_nodes']
        added = [n for n in nodes if n['id'] == desired['feature_id']]
        if len(added) != 1 or [n for n in nodes if n['id'] != desired['feature_id']] != before['features']['feature_nodes']:
            return [f'{cut} creation must append one feature and keep the others']
        if current['features']['feature_graph']['order'] != before['features']['feature_graph']['order']+[desired['feature_id']]:
            return [f'{cut} feature order differs']
        node, d, selection = added[0], added[0]['definition'], desired['selection']
        if (node.get('suppressed', False) or d.get('type') != cut or d.get('target_feature') != 'feature:extrude_base'
                or d.get(f'{SIZES[cut]}_expr') != desired[SIZES[cut]] or d.get('radius_law') is not None):
            return [f'{cut} target or radius source differs']
        if not math.isfinite(d[SIZES[cut]]['value_si']) or abs(d[SIZES[cut]]['value_si']*1000-desired['size_mm']) > 1e-9:
            return [f'{cut} resolved radius differs']
        single = selection['type'] != 'face_perimeter'
        if selection['type'] == 'vertical_edge':
            kind, role = 'edge', selection['corner'][:2]+'@'+selection['corner'][2:]
        else:
            kind, role = ('edge', 'top@'+selection['side']) if single else ('face', selection['face'])
        if d.get('face_ref' if single else 'edge_ref') is not None:
            return [f'{cut} must use one reference']
        refs, old = current['semantic_refs']['semantic_refs'], before['semantic_refs']['semantic_refs']
        used = [r for r in refs if r['ref_id'] == d.get(f'{kind}_ref')]
        if refs[:len(old)] != old or len(refs) > len(old)+1 or (len(refs) > len(old) and refs[-1:] != used):
            return [f'{cut} creation must keep existing references and add only its own']
        if len(used) != 1 or used[0]['kind'] != kind or used[0]['semantic'].get('role') != role or used[0].get('geometric_fingerprint') is not None:
            return [f'{cut} reference does not name the selected edge or face']
        return []
    except (OSError, ValueError, KeyError, TypeError):
        return [f'{cut} source evidence unavailable']


def placed_problems(data, desired, cut):
    """Integrate the remaining cross-sections, then check the exported surface."""
    selection, r = desired['selection'], desired['size_mm']/1000
    single = selection['type'] != 'face_perimeter'
    # A vertical edge is the same cut, seen from the x side of its corner.
    corner = selection.get('corner')
    axis, sign = SIDES[corner[:2] if corner else 'top' if single else selection['face']]
    across = [i for i in range(3) if i != axis]
    rounded = [SIDES[corner[2:] if corner else selection['side']]] if single else [(i, s) for i in across for s in [-1, 1]]
    full = PLATE[across[0]]*PLATE[across[1]]
    volume = PLATE[0]*PLATE[1]*PLATE[2]
    moment = [volume*v/2 for v in PLATE]
    for k in range(STEPS):
        if cut == 'fillet':
            angle = (k+.5)/STEPS*math.pi/2
            depth, inset, dt = r*(1-math.cos(angle)), r*(1-math.sin(angle)), r*math.sin(angle)*math.pi/2/STEPS
        else:
            depth, dt = r*(k+.5)/STEPS, r/STEPS
            inset = r-depth
        section = {i: [inset if (i, -1) in rounded else 0, PLATE[i]-(inset if (i, 1) in rounded else 0)] for i in across}
        left = math.prod(b-a for a, b in section.values())
        volume -= (full-left)*dt
        moment[axis] -= (full-left)*dt*(PLATE[axis]-depth if sign > 0 else depth)
        for i in across:
            moment[i] -= (full*PLATE[i]/2-left*sum(section[i])/2)*dt
    problems = physical_problems(data, bounds=((0, 0, 0), PLATE), expected_center=[m/volume for m in moment], expected_volume=volume)
    if problems:
        return problems
    faces = triangles(data)
    # The shared 1% tolerance exceeds a small fillet, so compare what was removed.
    removed, expected = PLATE[0]*PLATE[1]*PLATE[2]-mesh_volume(faces), PLATE[0]*PLATE[1]*PLATE[2]-volume
    if abs(removed-expected) > expected*REMOVAL_TOLERANCE[cut]:
        return [f'{cut} removed {removed*1e9:.6f} mm3 instead of {expected*1e9:.6f} mm3']
    points = [p for face in faces for p in face]
    for i, s in rounded:
        contacts = [False, False]
        for p in points:
            a = PLATE[i]-p[i] if s > 0 else p[i]
            b = PLATE[axis]-p[axis] if sign > 0 else p[axis]
            outside = math.hypot(r-a, r-b) > r+1e-6 if cut == 'fillet' else a+b < r-1e-6
            if a < r-1e-7 and b < r-1e-7 and outside:
                return ['material remains outside the reviewed size']
            contacts[0] |= abs(a) < 1e-6 and abs(b-r) < 1e-6
            contacts[1] |= abs(b) < 1e-6 and abs(a-r) < 1e-6
        if not all(contacts):
            return [f'{cut} does not meet both faces at its size']
    return []

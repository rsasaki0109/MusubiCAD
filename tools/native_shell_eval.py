"""ADR-120 independent source and fresh SI solid oracle for created shells."""
import copy
import itertools
import math
from arc_sector_eval import graph_source
from sketch_creation_eval import physical_problems, triangles, volume as mesh_volume

PLATE = (.04, .03, .01)
SIDES = {'+x': (0, 1), '-x': (0, -1), '+y': (1, 1), '-y': (1, -1), 'top': (2, 1), 'bottom': (2, -1)}


def source_problems(document, desired, baseline):
    """One feature and only its missing references were appended; authored source is intact."""
    try:
        current, before = graph_source(document), copy.deepcopy(baseline)
        for data in [current, before]:
            for p in data['parameters']['parameters'].values():
                p.pop('dirty', None)
        for key in before:
            if key not in ['features', 'semantic_refs'] and current.get(key) != before[key]:
                return [f'shell creation changed {key} source']
        nodes = current['features']['feature_nodes']
        added = [n for n in nodes if n['id'] == desired['feature_id']]
        if len(added) != 1 or [n for n in nodes if n['id'] != desired['feature_id']] != before['features']['feature_nodes']:
            return ['shell creation must append one feature and keep the others']
        if current['features']['feature_graph']['order'] != before['features']['feature_graph']['order']+[desired['feature_id']]:
            return ['shell feature order differs']
        node, d = added[0], added[0]['definition']
        if (node.get('suppressed', False) or d.get('type') != 'shell' or d.get('target_feature') != 'feature:extrude_base'
                or d.get('thickness_expr') != desired['thickness']):
            return ['shell target or thickness source differs']
        if not math.isfinite(d['thickness']['value_si']) or abs(d['thickness']['value_si']*1000-desired['thickness_mm']) > 1e-9:
            return ['shell resolved thickness differs']
        refs, old = current['semantic_refs']['semantic_refs'], before['semantic_refs']['semantic_refs']
        used = [next(r for r in refs if r['ref_id'] == name) for name in d['open_face_refs']]
        if refs[:len(old)] != old or any(r not in used for r in refs[len(old):]):
            return ['shell creation must keep existing references and add only its own']
        if sorted(r['semantic'].get('role') for r in used) != sorted(desired['open_faces']):
            return ['shell references do not name the open faces']
        if any(r['kind'] != 'face' or r.get('geometric_fingerprint') is not None for r in used):
            return ['shell must use plain semantic face references']
        return []
    except (OSError, ValueError, KeyError, TypeError, StopIteration):
        return ['shell source evidence unavailable']


def placed_problems(data, desired):
    """Sum the solid cells between the wall planes, then check every mesh corner."""
    t = desired['thickness_mm']/1000
    walls = [side for name, side in SIDES.items() if name not in desired['open_faces']]
    low = [t if (i, -1) in walls else 0 for i in range(3)]
    high = [PLATE[i]-(t if (i, 1) in walls else 0) for i in range(3)]
    cells = [[(0, low[i], True), (low[i], high[i], False), (high[i], PLATE[i], True)] for i in range(3)]
    volume, moment = 0, [0, 0, 0]
    for cell in itertools.product(*cells):
        if any(wall for _, _, wall in cell):
            part = math.prod(b-a for a, b, _ in cell)
            volume += part
            moment = [m+part*(a+b)/2 for m, (a, b, _) in zip(moment, cell)]
    problems = physical_problems(data, bounds=((0, 0, 0), PLATE), expected_center=[m/volume for m in moment], expected_volume=volume)
    if problems:
        return problems
    faces = triangles(data)
    if abs(mesh_volume(faces)-volume) > volume*1e-5:
        return [f'shell volume {mesh_volume(faces)*1e9:.6f} mm3 instead of {volume*1e9:.6f} mm3']
    points = {tuple(round(v*1e7) for v in p) for face in faces for p in face}
    def corners(a, b):
        return {tuple(round(v*1e7) for v in p) for p in itertools.product(*zip(a, b))}
    # Where three open faces meet, the outer corner itself is cut away.
    box = corners((0, 0, 0), PLATE)
    hollow = corners(low, high)
    gone, hollow = hollow & box, hollow-box
    near = lambda p, group: any(max(abs(x-y) for x, y in zip(p, q)) <= 1 for q in group)
    if not all(near(p, hollow | box-gone) for p in points) or not all(near(p, points) for p in hollow):
        return ['shell corners differ from the outer box and the requested hollow']
    return []

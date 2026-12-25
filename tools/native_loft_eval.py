"""ADR-123 independent source and fresh SI solid oracle for created lofts."""
import copy
import math
from arc_sector_eval import graph_source
from sketch_creation_eval import physical_problems, triangles, volume as mesh_volume

# Millimetres. Height of each plane; centre and size of each authored outline.
HEIGHTS = {'low': 0, 'mid': 15, 'top': 40}
BLOCK = {'low': (0, 0, 40, 30), 'mid': (2, 1, 24, 20), 'top': (0, 0, 30, 26)}
BORE = {'low': (0, 0, 8), 'mid': (2, 1, 5), 'top': (0, 0, 7)}


def source_problems(document, desired, baseline):
    """Exactly the requested loft features were appended; all other source is intact."""
    try:
        current, before = graph_source(document), copy.deepcopy(baseline)
        for data in [current, before]:
            for p in data['parameters']['parameters'].values():
                p.pop('dirty', None)
        for key in before:
            if key != 'features' and current.get(key) != before[key]:
                return [f'loft creation changed {key} source']
        lofts = desired['lofts']
        ids = [loft['feature_id'] for loft in lofts]
        nodes = current['features']['feature_nodes']
        if [n for n in nodes if n['id'] not in ids] != before['features']['feature_nodes'] or len(nodes) != len(before['features']['feature_nodes'])+len(ids):
            return ['loft creation must append its features and keep the others']
        if current['features']['feature_graph']['order'] != before['features']['feature_graph']['order']+ids:
            return ['loft feature order differs']
        target = None
        for loft in lofts:
            node = next(n for n in nodes if n['id'] == loft['feature_id'])
            d = node['definition']
            names = [f"{loft['outline']}_{plane}" for plane in loft['sections']]
            wanted = [{'sketch_feature': f'feature:{name}', 'profile_ref': f'sketch:{name}/profile:outer'} for name in names]
            if node.get('suppressed', False) or d.get('type') != 'loft' or d.get('sections') != wanted:
                return ['loft sections or their order differ']
            if d.get('operation') != loft['mode'] or d.get('target_feature') != target:
                return ['loft operation or target differs']
            target = loft['feature_id']
        return []
    except (OSError, ValueError, KeyError, TypeError, StopIteration):
        return ['loft source evidence unavailable']


def slice_at(faces, z):
    """Signed area and in-plane bounds (mm) of the mesh cut at height z (mm)."""
    area, points = 0, []
    for face in faces:
        p = [tuple(v*1000 for v in corner) for corner in face]
        cut = []
        for a, b in [(0, 1), (1, 2), (2, 0)]:
            if (p[a][2] < z) != (p[b][2] < z):
                t = (z-p[a][2])/(p[b][2]-p[a][2])
                cut.append((p[a][2] < z, tuple(p[a][i]+t*(p[b][i]-p[a][i]) for i in range(2))))
        if len(cut) == 2:
            # Outward faces: material lies left of the walk from the falling to the rising edge.
            start, end = [q for _, q in sorted(cut)]
            area += (start[0]*end[1]-start[1]*end[0])/2
            points += [start, end]
    if not points:
        return 0, None
    return area, [(min(q[i] for q in points), max(q[i] for q in points)) for i in range(2)]


def placed_problems(data, desired):
    """Slice the mesh at every section plane and compare it with the authored outlines."""
    planes = sorted({plane for loft in desired['lofts'] for plane in loft['sections']}, key=HEIGHTS.get)
    blocks = [loft for loft in desired['lofts'] if loft['outline'] == 'block']
    bores = [loft for loft in desired['lofts'] if loft['outline'] == 'bore']
    low, high = HEIGHTS[planes[0]], HEIGHTS[planes[-1]]
    try:
        faces = triangles(data)
        volume = mesh_volume(faces)
    except (ValueError, OverflowError):
        return ['actual SI STL absent or malformed']
    points = [p for face in faces for p in face]
    bounds = tuple(tuple(pick(p[i] for p in points) for i in range(3)) for pick in (min, max))
    if abs(bounds[0][2]*1000-low) > 1e-3 or abs(bounds[1][2]*1000-high) > 1e-3:
        return ['loft ends are not on the end planes']
    # Reused for its closed, oriented mesh check; the outline is checked below.
    problems = physical_problems(data, bounds=bounds, expected_volume=volume)
    if problems:
        return problems
    if 'volume_mm3' in desired and abs(volume*1e9-desired['volume_mm3']) > desired['volume_mm3']*1e-3:
        return ['loft volume differs']
    for plane in planes:
        height = HEIGHTS[plane]
        actual, box = slice_at(faces, min(max(height, low+1e-4), high-1e-4))
        x, y, w, h = BLOCK[plane]
        wanted = w*h if any(plane in loft['sections'] for loft in blocks) else 0
        if any(plane in loft['sections'] for loft in bores):
            wanted -= math.pi*BORE[plane][2]**2
        if abs(actual-wanted) > 3:
            return [f'{plane} section has {actual:.3f} mm2 instead of {wanted:.3f} mm2']
        if box is None or any(abs(a-b) > 5e-2 for a, b in zip(sum(box, ()), (x-w/2, x+w/2, y-h/2, y+h/2))):
            return [f'{plane} outline is not where it was drawn']
    return []

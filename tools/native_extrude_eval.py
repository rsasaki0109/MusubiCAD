"""ADR-128 independent source and fresh SI solid oracle for joined and cut extrusions."""
import copy
import math
from arc_sector_eval import graph_source
from native_loft_eval import slice_at
from sketch_creation_eval import physical_problems, triangles, volume as mesh_volume

# Millimetres. A 40 x 30 x 15 block, a 24 x 20 x 10 boss centred on (2, 1), and a
# bore of radius 7 that runs 30 mm down from the plane at 40, so from 25 to 10.
BLOCK, BOSS, BORE = 40*30, 24*20, 49*math.pi
LOW, HIGH = ((-20, 20), (-15, 15)), ((-10, 14), (-9, 11))
# For each number of steps: volume, top, and the area and outline at some heights.
SHAPES = {
    1: (BLOCK*15, 15, [(5, BLOCK, LOW), (12, BLOCK, LOW)]),
    2: (BLOCK*15+BOSS*10, 25, [(5, BLOCK, LOW), (12, BLOCK, LOW), (20, BOSS, HIGH)]),
    3: (BLOCK*15+BOSS*10-BORE*15, 25, [(5, BLOCK, LOW), (12, BLOCK-BORE, LOW), (20, BOSS-BORE, HIGH)]),
}


def source_problems(document, desired, baseline):
    """Exactly the requested extrusions were appended; all other source is intact."""
    try:
        current, before = graph_source(document), copy.deepcopy(baseline)
        for data in [current, before]:
            for p in data['parameters']['parameters'].values():
                p.pop('dirty', None)
        for key in before:
            if key != 'features' and current.get(key) != before[key]:
                return [f'extrude creation changed {key} source']
        extrudes = desired['extrudes']
        ids = [step['feature_id'] for step in extrudes]
        nodes = current['features']['feature_nodes']
        if [n for n in nodes if n['id'] not in ids] != before['features']['feature_nodes'] or len(nodes) != len(before['features']['feature_nodes'])+len(ids):
            return ['extrude creation must append its features and keep the others']
        if current['features']['feature_graph']['order'] != before['features']['feature_graph']['order']+ids:
            return ['extrude feature order differs']
        target = None
        for step in extrudes:
            node = next(n for n in nodes if n['id'] == step['feature_id'])
            d = node['definition']
            if node.get('suppressed', False) or d.get('type') != 'extrude' or d.get('sketch_feature') != f"feature:{step['outline']}" or d.get('length_expr') != step['length_expr']:
                return ['extrude outline or length differs']
            if d.get('operation') != step['mode'] or d.get('target_feature') != target:
                return ['extrude operation or target differs']
            target = step['feature_id']
        return []
    except (OSError, ValueError, KeyError, TypeError, StopIteration):
        return ['extrude source evidence unavailable']


def placed_problems(data, desired):
    """Compare the volume, the height and cuts through each level with the outlines."""
    wanted_volume, top, cuts = SHAPES[len(desired['extrudes'])]
    try:
        faces = triangles(data)
        volume = mesh_volume(faces)
    except (ValueError, OverflowError):
        return ['actual SI STL absent or malformed']
    points = [p for face in faces for p in face]
    bounds = tuple(tuple(pick(p[i] for p in points) for i in range(3)) for pick in (min, max))
    # Reused for its closed, oriented mesh check; the shape is checked below.
    problems = physical_problems(data, bounds=bounds, expected_volume=volume)
    if problems:
        return problems
    if abs(volume*1e9/wanted_volume-1) > 2e-3:
        return [f'extruded volume is {volume*1e9:.3f} mm3 instead of {wanted_volume:.3f} mm3']
    if abs(bounds[0][2]) > 1e-6 or abs(bounds[1][2]*1000-top) > 1e-3:
        return ['extruded body has the wrong height']
    for height, area, box in cuts:
        actual, found = slice_at(faces, height)
        if abs(actual/area-1) > 5e-3:
            return [f'the cut at {height} mm has {actual:.3f} mm2 instead of {area:.3f} mm2']
        if found is None or any(abs(a-b) > 1e-3 for a, b in zip(sum(found, ()), sum(box, ()))):
            return [f'the cut at {height} mm is not where the outline puts it']
    return []

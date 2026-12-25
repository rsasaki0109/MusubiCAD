"""ADR-125 independent source and fresh SI solid oracle for created sweeps."""
import copy
import math
from arc_sector_eval import graph_source
from native_loft_eval import slice_at
from sketch_creation_eval import physical_problems, triangles, volume as mesh_volume

# The path rises 30 mm along z, bends with radius 20 mm and runs 25 mm along x at
# z = 50 mm. All sizes are in millimetres.
BEND = math.pi/2*20
# For each set of outlines: area, distance of its centre from the path towards
# the inside of the bend, and reach to the outside, the inside and sideways.
PIPE, BORE, RAIL = 25*math.pi, 9*math.pi, 24
SHARED = 25*math.acos(4/5)-12  # part of the rail inside the pipe: a circular segment
SHARED_MOMENT = 2/3*3**3       # its moment about the pipe's centre
SHAPES = {
    ('pipe',): (PIPE, 0, 5, 5, 5),
    ('pipe', 'bore'): (PIPE-BORE, 0, 5, 5, 5),
    ('pipe', 'rail'): (PIPE+RAIL-SHARED, (RAIL*6-SHARED_MOMENT)/(PIPE+RAIL-SHARED), 5, 8, 5),
}


def source_problems(document, desired, baseline):
    """Exactly the requested sweep features were appended; all other source is intact."""
    try:
        current, before = graph_source(document), copy.deepcopy(baseline)
        for data in [current, before]:
            for p in data['parameters']['parameters'].values():
                p.pop('dirty', None)
        for key in before:
            if key != 'features' and current.get(key) != before[key]:
                return [f'sweep creation changed {key} source']
        sweeps = desired['sweeps']
        ids = [sweep['feature_id'] for sweep in sweeps]
        nodes = current['features']['feature_nodes']
        if [n for n in nodes if n['id'] not in ids] != before['features']['feature_nodes'] or len(nodes) != len(before['features']['feature_nodes'])+len(ids):
            return ['sweep creation must append its features and keep the others']
        if current['features']['feature_graph']['order'] != before['features']['feature_graph']['order']+ids:
            return ['sweep feature order differs']
        target = None
        for sweep in sweeps:
            node = next(n for n in nodes if n['id'] == sweep['feature_id'])
            d = node['definition']
            wanted = {'sketch_feature': f"feature:{sweep['outline']}", 'profile_ref': f"sketch:{sweep['outline']}/profile:outer", 'path_sketch_feature': 'feature:path'}
            if node.get('suppressed', False) or d.get('type') != 'sweep' or any(d.get(key) != value for key, value in wanted.items()):
                return ['sweep outline or path differs']
            if d.get('operation') != sweep['mode'] or d.get('target_feature') != target:
                return ['sweep operation or target differs']
            target = sweep['feature_id']
        return []
    except (OSError, ValueError, KeyError, TypeError, StopIteration):
        return ['sweep source evidence unavailable']


def placed_problems(data, desired):
    """Compare the volume and one cut through each straight run with the outlines."""
    area, inward, outside, inside, across = SHAPES[tuple(sweep['outline'] for sweep in desired['sweeps'])]
    wanted_volume = area*(30+25+BEND*(1-inward/20))*desired.get('scale', 1)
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
    if abs(volume*1e9/wanted_volume-1) > 2e-2:
        return [f'sweep volume is {volume*1e9:.3f} mm3 instead of {wanted_volume:.3f} mm3']
    if abs(bounds[0][2]) > 1e-6 or abs(bounds[1][0]*1000-45) > 1e-3:
        return ['sweep ends are not at the path ends']
    # Turning the axes keeps the orientation, so the same cut serves both runs.
    turned = [[(y, z, x) for x, y, z in face] for face in faces]
    for name, mesh, height, box in [('rise', faces, 15, [(-outside, inside), (-across, across)]),
                                    ('run', turned, 32.5, [(-across, across), (50-inside, 50+outside)])]:
        actual, found = slice_at(mesh, height)
        if abs(actual/area-1) > 2e-2:
            return [f'{name} has a cut of {actual:.3f} mm2 instead of {area:.3f} mm2']
        if found is None or any(abs(a-b) > 6e-2 for a, b in zip(sum(found, ()), sum(box, ()))):
            return [f'{name} is not where the path puts it']
    return []

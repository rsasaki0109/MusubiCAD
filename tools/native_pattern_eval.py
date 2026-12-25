"""ADR-122 independent source and fresh SI solid oracle for created patterns."""
import copy
import math
from arc_sector_eval import graph_source
from sketch_creation_eval import physical_problems, triangles, volume as mesh_volume

# Millimetres: the plate, and one pin of radius 3 standing on z = 0.
PLATE, PIN, RADIUS, PIN_LENGTH = (60, 40, 8), (18, 14), 3, 12
DIRECTIONS = {'+x': (1, 0, 0), '-x': (-1, 0, 0), '+y': (0, 1, 0), '-y': (0, -1, 0)}


def source_problems(document, desired, baseline):
    """Exactly one pattern feature was appended; all other source is intact."""
    try:
        current, before = graph_source(document), copy.deepcopy(baseline)
        for data in [current, before]:
            for p in data['parameters']['parameters'].values():
                p.pop('dirty', None)
        for key in before:
            if key != 'features' and current.get(key) != before[key]:
                return [f'pattern creation changed {key} source']
        nodes = current['features']['feature_nodes']
        added = [n for n in nodes if n['id'] == desired['feature_id']]
        if len(added) != 1 or [n for n in nodes if n['id'] != desired['feature_id']] != before['features']['feature_nodes']:
            return ['pattern creation must append one feature and keep the others']
        if current['features']['feature_graph']['order'] != before['features']['feature_graph']['order']+[desired['feature_id']]:
            return ['pattern feature order differs']
        node, d = added[0], added[0]['definition']
        wanted = {'type': desired['layout']+'_pattern', 'source_feature': 'feature:pin', 'target_feature': 'feature:plate',
                  'operation': {'cut': 'cut', 'join': 'union'}[desired['mode']], 'count': desired['count']}
        if node.get('suppressed', False) or any(d.get(k) != v for k, v in wanted.items()):
            return ['pattern bodies, operation or count source differs']
        if desired['layout'] == 'linear':
            if tuple(d['direction_m']) != DIRECTIONS[desired['direction']] or d.get('spacing_expr') != desired['spacing']:
                return ['pattern direction or spacing source differs']
            if not abs(d['spacing']['value_si']*1000-desired['spacing_mm']) < 1e-9:
                return ['pattern resolved spacing differs']
        elif tuple(d['axis_direction_m']) != (0, 0, 1) or not all(
                abs(a*1000-b) < 1e-6 for a, b in zip(d['axis_origin_m'][:2], (PLATE[0]/2, PLATE[1]/2))):
            return ['pattern axis differs']
        return []
    except (OSError, ValueError, KeyError, TypeError):
        return ['pattern source evidence unavailable']


def places(desired):
    if desired['layout'] == 'linear':
        d = DIRECTIONS[desired['direction']]
        return [(PIN[0]+d[0]*desired['spacing_mm']*i, PIN[1]+d[1]*desired['spacing_mm']*i) for i in range(desired['count'])]
    x, y = PIN[0]-PLATE[0]/2, PIN[1]-PLATE[1]/2
    turns = [math.tau*i/desired['count'] for i in range(desired['count'])]
    return [(PLATE[0]/2+math.cos(a)*x-math.sin(a)*y, PLATE[1]/2+math.sin(a)*x+math.cos(a)*y) for a in turns]


def placed_problems(data, desired):
    """Exact prisms, then every round mesh corner must lie on one expected cylinder."""
    cut = desired['mode'] == 'cut'
    bottom, top, sign = (0, PLATE[2], -1) if cut else (PLATE[2], PIN_LENGTH, 1)
    part, plate = sign*math.pi*RADIUS**2*(top-bottom), math.prod(PLATE)
    centers = places(desired)
    volume = plate+part*len(centers)
    moment = [plate*side/2+sum(part*(*c, (bottom+top)/2)[i] for c in centers) for i, side in enumerate(PLATE)]
    height = PLATE[2] if cut else PIN_LENGTH
    problems = physical_problems(data, bounds=((0, 0, 0), (PLATE[0]/1000, PLATE[1]/1000, height/1000)),
                                 expected_center=[m/volume/1000 for m in moment], expected_volume=volume*1e-9)
    if problems:
        return problems
    faces = triangles(data)
    # Chords lie inside a circle, so a mesh is off by less than 1 % of the round part.
    if abs(mesh_volume(faces)*1e9-volume) > abs(part)*len(centers)*.01:
        return ['pattern volume differs from equal copies']
    points = {tuple(round(v*1e6, 3) for v in p) for face in faces for p in face}
    corners = {(x*1000, y*1000) for x in (0, PLATE[0]) for y in (0, PLATE[1])}
    seen = {}
    for x, y, z in points:
        if any(math.hypot(x-a, y-b) < 1 for a, b in corners):
            continue
        near = [i for i, c in enumerate(centers) if abs(math.hypot(x/1000-c[0], y/1000-c[1])-RADIUS) < 1e-3]
        # A joined pin shares the plate's bottom plane, where its outline may remain.
        if len(near) == 1 and not cut and abs(z) <= 1:
            continue
        if len(near) != 1 or min(abs(z-bottom*1000), abs(z-top*1000)) > 1:
            return ['a round edge is not on an expected copy']
        seen.setdefault(near[0], set()).add(round(z/1000))
    if seen != {i: {bottom, top} for i in range(len(centers))}:
        return ['a copy is missing']
    return []

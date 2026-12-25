"""ADR-116 independent original-source and fresh SI solid oracle for created revolves."""
import copy
import math
from rectangular_revolve_eval import graph_source, physical

DIRECTIONS = {('Y', False): [0, 1, 0], ('Y', True): [0, -1, 0]}


def source_problems(document, desired, baseline):
    """Exactly one expected revolve was appended and every authored source is intact."""
    try:
        current, before = graph_source(document), copy.deepcopy(baseline)
        for data in [current, before]:
            for p in data['parameters']['parameters'].values():
                p.pop('dirty', None)
        for key in before:
            if key != 'features' and current.get(key) != before[key]:
                return [f'revolve creation changed {key} source']
        nodes = current['features']['feature_nodes']
        added = [n for n in nodes if n['id'] == desired['feature_id']]
        if len(added) != 1 or [n for n in nodes if n['id'] != desired['feature_id']] != before['features']['feature_nodes']:
            return ['revolve creation must append one feature and keep the others']
        if current['features']['feature_graph']['order'] != before['features']['feature_graph']['order']+[desired['feature_id']]:
            return ['revolve feature order differs']
        node, d = added[0], added[0]['definition']
        axis = desired['axis']
        wanted = {'type': 'revolve', 'sketch_feature': 'feature:sketch_revolve_profile',
                  'profile_ref': 'sketch:revolve_profile/profile:outer', 'operation': 'new_body', 'angle_expr': desired['angle']}
        if node.get('suppressed', False) or any(d.get(k) != v for k, v in wanted.items()) or d.get('target_feature') is not None:
            return ['revolve profile, operation or angle source differs']
        if axis['type'] == 'datum':
            if d.get('axis_feature') != axis['feature_id']:
                return ['revolve must keep the live datum axis']
        elif d.get('axis_feature') is not None or d['axis_origin_m'] != [0, 0, 0] or d['axis_direction_m'] != DIRECTIONS[axis['axis'], axis['reversed']]:
            return ['revolve global axis differs']
        if not math.isfinite(d['angle_rad']) or abs(d['angle_rad']-math.radians(desired['degrees'])) > 1e-9:
            return ['revolve resolved angle differs']
        return []
    except (OSError, ValueError, KeyError, TypeError):
        return ['revolve source evidence unavailable']


def placed_problems(data, desired):
    axis = desired['axis']
    return physical(data, 'XY', desired['degrees'], 5 if axis['type'] == 'datum' else 0,
                    negative_axis=axis.get('reversed', False))

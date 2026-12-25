"""ADR-124 independent source oracle for created offset planes."""
import copy
import math
from arc_sector_eval import graph_source


def source_problems(document, desired, baseline):
    """Exactly the requested planes were appended; all other source is intact."""
    try:
        current, before = graph_source(document), copy.deepcopy(baseline)
        for data in [current, before]:
            for p in data['parameters']['parameters'].values():
                p.pop('dirty', None)
        for key in before:
            if key != 'features' and current.get(key) != before[key]:
                return [f'plane creation changed {key} source']
        planes = desired['planes']
        ids = [plane['feature_id'] for plane in planes]
        nodes, old = current['features']['feature_nodes'], before['features']['feature_nodes']
        if [n for n in nodes if n['id'] not in ids] != old or len(nodes) != len(old)+len(ids):
            return ['plane creation must append its features and keep the others']
        if current['features']['feature_graph']['order'] != before['features']['feature_graph']['order']+ids:
            return ['plane feature order differs']
        for plane in planes:
            node = next(n for n in nodes if n['id'] == plane['feature_id'])
            d = node['definition']
            base = ({'type': 'datum_plane', 'feature_id': plane['datum_plane']} if 'datum_plane' in plane
                    else {'type': 'global', 'plane': plane['plane']})
            if node.get('suppressed', False) or d.get('type') != 'datum_plane' or d.get('base') != base:
                return ['plane base differs']
            if d.get('offset_expr') != plane['offset_expr']:
                return ['plane offset expression differs']
            if not math.isclose(d['offset']['value_si']*1000, plane['offset_mm'], abs_tol=1e-6):
                return ['plane offset differs']
        return []
    except (OSError, ValueError, KeyError, TypeError, StopIteration):
        return ['plane source evidence unavailable']

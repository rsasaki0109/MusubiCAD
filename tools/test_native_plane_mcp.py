"""ADR-124 actual typed MCP/Agent plane creation, refusal, history and independent eval."""
import argparse
import copy
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import mcp_eval
from native_plane_eval import graph_source, source_problems
from sketch_creation_eval import triangles
from test_cylindrical_draft_mcp import Client, canonical_digest, digest

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT/'examples/native_loft_sections.ocad.d'


def plane(number, base, expr, mm):
    return {'feature_id': f'feature:plane_{number}', **base, 'offset_expr': expr, 'offset_mm': mm}


# A 5 mm high pin of radius 3 mm is drawn on the last plane of each case. The
# range it must span along the one plane normal is written out by hand (mm).
CASES = [
    {'planes': [plane(1, {'plane': 'XY'}, '25 mm', 25), plane(2, {'datum_plane': 'feature:plane_1'}, 'top_height / 2 - 60 mm', -40)],
     'axis': 2, 'span': (-15, -10)},
    {'planes': [plane(1, {'datum_plane': 'feature:top_plane'}, 'mid_height', 15)], 'axis': 2, 'span': (55, 60)},
    {'planes': [plane(1, {'plane': 'YZ'}, '-top_height', -40)], 'axis': 0, 'span': (-40, -35)},
]


def pin_patch(feature_id):
    entity = lambda value: {'type': 'add_sketch_entity', 'sketch_id': 'sketch:pin', 'entity': {'construction': False, **value}}
    feature = lambda name, definition: {'type': 'add_feature', 'position': {'at': 'end'},
                                        'node': {'id': f'feature:{name}', 'name': name, 'suppressed': False, 'definition': definition}}
    return {'operations': [
        {'type': 'add_sketch', 'id': 'sketch:pin', 'name': 'Pin', 'workplane': {'type': 'datum_plane', 'feature_id': feature_id}},
        entity({'type': 'point', 'id': 'ent:pin_center', 'x': '0 mm', 'y': '0 mm'}),
        entity({'type': 'circle', 'id': 'ent:pin_circle', 'center': 'ent:pin_center', 'radius': 0.003}),
        feature('pin_sketch', {'type': 'sketch', 'sketch_id': 'sketch:pin'}),
        feature('pin', {'type': 'extrude', 'sketch_feature': 'feature:pin_sketch', 'profile_ref': 'sketch:pin/profile:outer',
                        'extent': {'type': 'distance', 'length': {'value_si': 0.005}}, 'operation': 'new_body', 'length_expr': '5 mm'})]}


def exercise(binary, root, case):
    mcp, agent = Client(binary, 'mcp'), Client(binary, 'agent')
    doc, peer = root/'part.ocad.d', root/'peer.ocad.d'
    try:
        mcp.call('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': 'native-plane', 'version': '1'}})
        shutil.copytree(SOURCE, doc)
        shutil.copytree(doc, peer)
        baseline, history = graph_source(doc), None

        def parity(tool, args):
            result = mcp.tool(tool, {'path': str(doc), **args})
            twin = agent.call(f'opencad.{tool}', {'path': str(peer), **args})
            assert twin.get('result') == result, twin
            assert canonical_digest(doc) == canonical_digest(peer)
            return result

        for step in case['planes']:
            before, stable = canonical_digest(doc), digest(doc)
            state = parity('inspect_plane_creation', {})
            assert [c['plane'] for c in state['planes']] == ['XY', 'XZ', 'YZ']
            assert {'feature:mid_plane', 'feature:top_plane'} <= {c['feature_id'] for c in state['datum_planes']}
            create = json.loads((ROOT/'examples/agent/create_native_plane.json').read_text())['create']
            del create['datum_plane']
            base = {k: step[k] for k in ['plane', 'datum_plane'] if k in step}
            create.update(revision=state['revision'], offset_expr=step['offset_expr'], **base)
            free = {k: v for k, v in create.items() if k not in base}
            for bad in [free, {**free, 'plane': 'XY', 'datum_plane': 'feature:top_plane'}, {**free, 'plane': None}, {**free, 'plane': 'ZX'},
                        {**free, 'datum_plane': 'feature:block_low'}, {**free, 'datum_plane': 'feature:absent'},
                        *({**create, key: value} for key, value in [('document_id', 'doc:foreign'), ('revision', 'stale'), ('name', ' '), ('flip', True),
                          ('offset_expr', '0 mm'), ('offset_expr', 'mid_height - 15 mm'), ('offset_expr', '20'), ('offset_expr', '20 deg'), ('offset_expr', 'absent'), ('offset_expr', '')])]:
                mcp.tool('apply_plane_create', {'path': str(doc), 'create': bad}, error=True)
                assert 'error' in agent.call('opencad.apply_plane_create', {'path': str(peer), 'create': bad}), bad
                assert digest(doc) == stable and canonical_digest(peer) == before
            plan = parity('plan_plane_create', {'create': create})
            assert plan['feature_id'] == step['feature_id'] and digest(doc) == stable
            args = {'create': create} if history is None else {'create': create, 'history': history}
            history, after = parity('apply_plane_create', args)['history']['history'], canonical_digest(doc)
            for operation, wanted in [('undo', before), ('redo', after)]:
                result, twin = [agent.call(f'opencad.history_{operation}_document', {'path': str(p), 'history': history})['result'] for p in [doc, peer]]
                assert result == twin
                history = result['history']
                assert canonical_digest(doc) == wanted and canonical_digest(peer) == wanted

        assert source_problems(doc, case, baseline) == [], source_problems(doc, case, baseline)
        for other in CASES:
            assert other is case or source_problems(doc, other, baseline)
        wrong = root/'wrong.ocad.d'
        shutil.copytree(doc, wrong)
        for mutation in ['base', 'offset', 'literal', 'suppressed', 'sketch', 'parameter']:
            candidate = copy.deepcopy(graph_source(doc))
            node = next(n for n in candidate['features']['feature_nodes'] if n['id'] == 'feature:plane_1')
            if mutation == 'base':
                node['definition']['base'] = {'type': 'global', 'plane': 'XZ'}
            elif mutation == 'offset':
                node['definition']['offset']['value_si'] += 1e-3
            elif mutation == 'literal':
                node['definition']['offset_expr'] = '1 mm'
            elif mutation == 'suppressed':
                node['suppressed'] = True
            elif mutation == 'sketch':
                candidate['sketches']['sketches'].pop()
            else:
                candidate['parameters']['parameters']['param:mid_height']['expr'] = '16 mm'
            for name, value in candidate.items():
                (wrong/'graph'/f'{name}.json').write_text(json.dumps(value))
            assert source_problems(wrong, case, baseline), mutation

        saved = digest(doc)
        mcp.tool('apply_plane_create', {'path': str(doc), 'create': create, 'history': history}, error=True)
        assert digest(doc) == saved
        if case is CASES[1]:
            task = next(t for t in json.loads(mcp_eval.TASKS.read_text())['tasks'] if t['id'] == 'create_native_plane')
            regen = subprocess.run([str(binary), 'regen', str(doc)], capture_output=True, text=True, check=True)
            graded = mcp_eval.check(task, doc, regen.stdout, binary, root)
            assert graded == (True, []), graded

        # Measure where a solid drawn on the new plane really ends up.
        patch, stl = root/'pin.json', root/'pin.stl'
        patch.write_text(json.dumps(pin_patch(case['planes'][-1]['feature_id'])))
        subprocess.run([str(binary), 'patch', str(doc), str(patch)], capture_output=True, check=True)
        mcp.tool('export_document', {'path': str(doc), 'output': str(stl)})
        points = [p for face in triangles(stl.read_bytes()) for p in face]
        for axis in range(3):
            low, high = case['span'] if axis == case['axis'] else (-3, 3)
            values = [p[axis]*1000 for p in points]
            assert abs(min(values)-low) < 5e-2 and abs(max(values)-high) < 5e-2, (axis, min(values), max(values))
        return {'planes': [step['feature_id'] for step in case['planes']], 'mcp_requests': mcp.count, 'agent_requests': agent.count}
    finally:
        mcp.close()
        agent.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--musubicad', type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='musubicad-native-plane-') as folder:
        cases = []
        for i, case in enumerate(CASES):
            root = Path(folder)/str(i)
            root.mkdir()
            cases.append(exercise(args.musubicad.resolve(), root, case))
    print(json.dumps({'cases': cases, 'model_turns': 0, 'typed_mcp_agent_parity': True,
                      'readonly_atomic_refusal_history': True, 'independent_source_and_physics': True}))


if __name__ == '__main__':
    main()

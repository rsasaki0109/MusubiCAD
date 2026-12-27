"""ADR-122 actual typed MCP/Agent pattern creation, refusal, history and independent eval."""
import argparse
import copy
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import mcp_eval
from native_pattern_eval import graph_source, placed_problems, source_problems
from test_cylindrical_draft_mcp import Client, canonical_digest, digest

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT/'examples/native_pattern_stock.ocad.d'
CASES = [
    {'mode': 'cut', 'layout': 'linear', 'direction': '+x', 'spacing': 'hole_pitch', 'spacing_mm': 20, 'count': 2},
    {'mode': 'join', 'layout': 'linear', 'direction': '+y', 'spacing': '1 cm', 'spacing_mm': 10, 'count': 3},
    {'mode': 'cut', 'layout': 'circular', 'count': 4},
]


def exercise(binary, root, case):
    mcp, agent = Client(binary, 'mcp'), Client(binary, 'agent')
    doc, peer = root/'part.ocad.d', root/'peer.ocad.d'
    linear = case['layout'] == 'linear'
    try:
        mcp.call('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': 'native-pattern', 'version': '1'}})
        shutil.copytree(SOURCE, doc)
        shutil.copytree(doc, peer)
        baseline, before, stable = graph_source(doc), canonical_digest(doc), digest(doc)

        def parity(tool, args):
            result = mcp.tool(tool, {'path': str(doc), **args})
            twin = agent.call(f'opencad.{tool}', {'path': str(peer), **args})
            assert twin.get('result') == result, twin
            assert canonical_digest(doc) == canonical_digest(peer)
            return result

        state = parity('inspect_pattern_creation', {})
        assert [(c['source_feature'], c['target_feature']) for c in state['choices']] == [('feature:pin', 'feature:plate')]
        create = json.loads((ROOT/'examples/agent/create_native_pattern.json').read_text())['create']
        layout = {'type': 'linear', 'direction': case['direction'], 'spacing': case['spacing']} if linear else {'type': 'circular'}
        create.update(revision=state['revision'], mode=case['mode'], layout=layout, count=case['count'])
        row = {'type': 'linear', 'direction': '+x', 'spacing': '20 mm'}
        for key, value in [('document_id', 'doc:foreign'), ('revision', 'stale'), ('source_feature', 'feature:plate'),
                           ('target_feature', 'feature:pin'), ('mode', 'intersect'), ('count', 1), ('count', 65), ('count', 2.5), ('count', -2),
                           ('layout', {**row, 'spacing': '20'}), ('layout', {**row, 'spacing': '20 deg'}), ('layout', {**row, 'spacing': '5 mm'}),
                           ('layout', {**row, 'spacing': '100 mm'}), ('layout', {**row, 'spacing': '-20 mm'}), ('layout', {**row, 'direction': 'x'}),
                           ('layout', {'type': 'linear', 'direction': '+x'}), ('layout', {'type': 'circular', 'axis': '+z'}),
                           ('offsets', [[0, 0, 0]]), ('name', ' ')]:
            bad = {**create, key: value}
            mcp.tool('apply_pattern_create', {'path': str(doc), 'create': bad}, error=True)
            assert 'error' in agent.call('opencad.apply_pattern_create', {'path': str(peer), 'create': bad}), bad
            assert digest(doc) == stable and canonical_digest(peer) == before
        plan = parity('plan_pattern_create', {'create': create})
        assert plan['feature_id'] == 'feature:pattern_1' and len(plan['copy_centers_m']) == case['count'] and digest(doc) == stable
        result = parity('apply_pattern_create', {'create': create})
        history, after = result['history']['history'], canonical_digest(doc)
        for operation, wanted in [('undo', before), ('redo', after)]:
            result, twin = [agent.call(f'opencad.history_{operation}_document', {'path': str(p), 'history': history})['result'] for p in [doc, peer]]
            assert result == twin
            history = result['history']
            assert canonical_digest(doc) == wanted and canonical_digest(peer) == wanted

        desired = {'feature_id': 'feature:pattern_1', **case}
        assert source_problems(doc, desired, baseline) == [], source_problems(doc, desired, baseline)
        stl = root/'actual.stl'
        mcp.tool('export_document', {'path': str(doc), 'output': str(stl)})
        assert placed_problems(stl.read_bytes(), desired) == [], (case, placed_problems(stl.read_bytes(), desired))
        for wrong in [{'mode': 'join' if case['mode'] == 'cut' else 'cut'}, {'count': case['count']+1},
                      {'spacing_mm': case['spacing_mm']*1.001} if linear else {'count': case['count']-1}]:
            assert placed_problems(stl.read_bytes(), {**desired, **wrong}), wrong
        wrong = root/'wrong.ocad.d'
        shutil.copytree(doc, wrong)
        for mutation in ['placement', 'count', 'target', 'operation', 'sketch', 'parameter']:
            candidate = copy.deepcopy(graph_source(doc))
            d = next(n for n in candidate['features']['feature_nodes'] if n['id'] == 'feature:pattern_1')['definition']
            if mutation == 'placement':
                d['direction_m' if linear else 'axis_origin_m'] = [0, 0, 1]
            elif mutation == 'count':
                d['count'] += 1
            elif mutation == 'target':
                d['target_feature'] = 'feature:pin'
            elif mutation == 'operation':
                d['operation'] = 'union' if case['mode'] == 'cut' else 'cut'
            elif mutation == 'sketch':
                candidate['sketches']['sketches'].pop()
            else:
                candidate['parameters']['parameters']['param:hole_pitch']['expr'] = '21 mm'
            for name, value in candidate.items():
                (wrong/'graph'/f'{name}.json').write_text(json.dumps(value))
            assert source_problems(wrong, desired, baseline), mutation

        saved = digest(doc)
        mcp.tool('apply_pattern_create', {'path': str(doc), 'create': create, 'history': history}, error=True)
        assert digest(doc) == saved
        following = parity('inspect_pattern_creation', {})
        assert following['suggested_feature_id'] == 'feature:pattern_2' and following['choices'] == []
        if case is CASES[0]:
            task = next(t for t in json.loads(mcp_eval.TASKS.read_text())['tasks'] if t['id'] == 'create_native_pattern')
            regen = subprocess.run([str(binary), 'regen', str(doc)], capture_output=True, text=True, check=True)
            graded = mcp_eval.check(task, doc, regen.stdout, binary, root)
            assert graded == (True, []), graded
            assert not mcp_eval.check(task, doc, regen.stdout)[0]
        # MCAD-P17-066: change the count of the made pattern.
        tree = parity('list_features', {})
        assert next(r for r in tree['rows'] if r['id'] == 'feature:pattern_1')['count'] == case['count']

        def recount(count):
            return {'revision': tree['revision'], 'edit': {'operation': 'set_count', 'id': 'feature:pattern_1', 'count': count}}
        # A third copy of the row of two would cross the plate edge.
        for count in [1, 65, 2.5, -2] + ([3] if case['count'] == 2 else []):
            mcp.tool('apply_feature_edit', {'path': str(doc), **recount(count)}, error=True)
            assert digest(doc) == saved, count
        if case['count'] > 2:
            fewer = {**case, 'count': case['count'] - 1}
            parity('apply_feature_edit', recount(fewer['count']))
            mcp.tool('export_document', {'path': str(doc), 'output': str(stl)})
            assert placed_problems(stl.read_bytes(), fewer) == [], fewer
        return {**case, 'mcp_requests': mcp.count, 'agent_requests': agent.count}
    finally:
        mcp.close()
        agent.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--musubicad', type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='musubicad-native-pattern-') as folder:
        cases = []
        for i, case in enumerate(CASES):
            root = Path(folder)/str(i)
            root.mkdir()
            cases.append(exercise(args.musubicad.resolve(), root, case))
    print(json.dumps({'cases': cases, 'model_turns': 0, 'typed_mcp_agent_parity': True,
                      'readonly_atomic_refusal_history': True, 'independent_source_and_physics': True}))


if __name__ == '__main__':
    main()

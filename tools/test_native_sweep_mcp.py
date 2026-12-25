"""ADR-125 actual typed MCP/Agent sweep creation, refusal, history and independent eval."""
import argparse
import copy
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import mcp_eval
from native_sweep_eval import graph_source, placed_problems, source_problems
from test_cylindrical_draft_mcp import Client, canonical_digest, digest

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT/'examples/native_sweep_sketches.ocad.d'
PAIRS = [(f'feature:{outline}', f'feature:{path}') for outline in ['pipe', 'bore', 'rail'] for path in ['path', 'corner']]


def sweep(number, name, mode):
    return {'feature_id': f'feature:sweep_{number}', 'outline': name, 'mode': mode}


CASES = [
    {'sweeps': [sweep(1, 'pipe', 'new_body')]},
    {'sweeps': [sweep(1, 'pipe', 'new_body'), sweep(2, 'bore', 'cut')]},
    {'sweeps': [sweep(1, 'pipe', 'new_body'), sweep(2, 'rail', 'join')]},
]


def outline(name):
    return {'sketch_feature': f'feature:{name}', 'profile_ref': f'sketch:{name}/profile:outer', 'path_sketch_feature': 'feature:path'}


def exercise(binary, root, case):
    mcp, agent = Client(binary, 'mcp'), Client(binary, 'agent')
    doc, peer = root/'part.ocad.d', root/'peer.ocad.d'
    try:
        mcp.call('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': 'native-sweep', 'version': '1'}})
        shutil.copytree(SOURCE, doc)
        shutil.copytree(doc, peer)
        baseline, history = graph_source(doc), None

        def parity(tool, args):
            result = mcp.tool(tool, {'path': str(doc), **args})
            twin = agent.call(f'opencad.{tool}', {'path': str(peer), **args})
            assert twin.get('result') == result, twin
            assert canonical_digest(doc) == canonical_digest(peer)
            return result

        for step in case['sweeps']:
            before, stable = canonical_digest(doc), digest(doc)
            state = parity('inspect_sweep_creation', {})
            assert [(c['sketch_feature'], c['path_sketch_feature']) for c in state['choices']] == PAIRS
            assert state['modes'] == (['new_body'] if history is None else ['join', 'cut'])
            create = json.loads((ROOT/'examples/agent/create_native_sweep.json').read_text())['create']
            create.update(revision=state['revision'], mode=step['mode'], **outline(step['outline']))
            for key, value in [('document_id', 'doc:foreign'), ('revision', 'stale'), ('mode', 'intersect'), ('mode', 'join' if history is None else 'new_body'),
                               ('sketch_feature', 'feature:absent'), ('profile_ref', 'sketch:rail/profile:absent'), ('path_sketch_feature', 'feature:bore'),
                               ('path_sketch_feature', 'feature:corner'), ('path_sketch_feature', None), ('twist', '5 deg'), ('name', ' ')]:
                bad = {**create, key: value}
                mcp.tool('apply_sweep_create', {'path': str(doc), 'create': bad}, error=True)
                assert 'error' in agent.call('opencad.apply_sweep_create', {'path': str(peer), 'create': bad}), bad
                assert digest(doc) == stable and canonical_digest(peer) == before
            plan = parity('plan_sweep_create', {'create': create})
            assert plan['feature_id'] == step['feature_id'] and digest(doc) == stable
            args = {'create': create} if history is None else {'create': create, 'history': history}
            history, after = parity('apply_sweep_create', args)['history']['history'], canonical_digest(doc)
            for operation, wanted in [('undo', before), ('redo', after)]:
                result, twin = [agent.call(f'opencad.history_{operation}_document', {'path': str(p), 'history': history})['result'] for p in [doc, peer]]
                assert result == twin
                history = result['history']
                assert canonical_digest(doc) == wanted and canonical_digest(peer) == wanted

        assert source_problems(doc, case, baseline) == [], source_problems(doc, case, baseline)
        stl = root/'actual.stl'
        mcp.tool('export_document', {'path': str(doc), 'output': str(stl)})
        assert placed_problems(stl.read_bytes(), case) == [], (case, placed_problems(stl.read_bytes(), case))
        for other in CASES:
            assert other is case or source_problems(doc, other, baseline) and placed_problems(stl.read_bytes(), other), other
        assert placed_problems(stl.read_bytes(), {**case, 'scale': 1.1})
        wrong = root/'wrong.ocad.d'
        shutil.copytree(doc, wrong)
        for mutation in ['path', 'operation', 'suppressed', 'sketch', 'parameter']:
            candidate = copy.deepcopy(graph_source(doc))
            node = next(n for n in candidate['features']['feature_nodes'] if n['id'] == 'feature:sweep_1')
            if mutation == 'path':
                node['definition']['path_sketch_feature'] = 'feature:corner'
            elif mutation == 'operation':
                node['definition']['operation'] = 'cut'
            elif mutation == 'suppressed':
                node['suppressed'] = True
            elif mutation == 'sketch':
                candidate['sketches']['sketches'].pop()
            else:
                candidate['parameters']['parameters']['param:bend_radius']['expr'] = '21 mm'
            for name, value in candidate.items():
                (wrong/'graph'/f'{name}.json').write_text(json.dumps(value))
            assert source_problems(wrong, case, baseline), mutation

        saved = digest(doc)
        mcp.tool('apply_sweep_create', {'path': str(doc), 'create': create, 'history': history}, error=True)
        assert digest(doc) == saved
        if case is CASES[0]:
            task = next(t for t in json.loads(mcp_eval.TASKS.read_text())['tasks'] if t['id'] == 'create_native_sweep')
            regen = subprocess.run([str(binary), 'regen', str(doc)], capture_output=True, text=True, check=True)
            graded = mcp_eval.check(task, doc, regen.stdout, binary, root)
            assert graded == (True, []), graded
            assert not mcp_eval.check(task, doc, regen.stdout)[0]
        return {'sweeps': [step['feature_id'] for step in case['sweeps']], 'mcp_requests': mcp.count, 'agent_requests': agent.count}
    finally:
        mcp.close()
        agent.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--musubicad', type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='musubicad-native-sweep-') as folder:
        cases = []
        for i, case in enumerate(CASES):
            root = Path(folder)/str(i)
            root.mkdir()
            cases.append(exercise(args.musubicad.resolve(), root, case))
    print(json.dumps({'cases': cases, 'model_turns': 0, 'typed_mcp_agent_parity': True,
                      'readonly_atomic_refusal_history': True, 'independent_source_and_physics': True}))


if __name__ == '__main__':
    main()

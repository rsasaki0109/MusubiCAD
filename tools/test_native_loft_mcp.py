"""ADR-123 actual typed MCP/Agent loft creation, refusal, history and independent eval."""
import argparse
import copy
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import mcp_eval
from native_loft_eval import graph_source, placed_problems, source_problems
from test_cylindrical_draft_mcp import Client, canonical_digest, digest

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT/'examples/native_loft_sections.ocad.d'
THREE = ['low', 'mid', 'top']


def loft(number, outline, sections, mode):
    return {'feature_id': f'feature:loft_{number}', 'outline': outline, 'sections': sections, 'mode': mode}


# Straight two-section lofts have the exact volume h/6 (A0 + 4 Am + A1).
CASES = [
    {'lofts': [loft(1, 'block', THREE, 'new_body')]},
    {'lofts': [loft(1, 'block', THREE, 'new_body'), loft(2, 'bore', THREE, 'cut')]},
    {'lofts': [loft(1, 'block', ['low', 'mid'], 'new_body'), loft(2, 'block', ['mid', 'top'], 'join')],
     'volume_mm3': 15/6*(1200+4*32*25+480)+25/6*(480+4*27*23+780)},
    {'lofts': [loft(1, 'block', ['top', 'low'], 'new_body')], 'volume_mm3': 40/6*(1200+4*35*28+780)},
]


def section(outline, plane):
    return {'sketch_feature': f'feature:{outline}_{plane}', 'profile_ref': f'sketch:{outline}_{plane}/profile:outer'}


def exercise(binary, root, case):
    mcp, agent = Client(binary, 'mcp'), Client(binary, 'agent')
    doc, peer = root/'part.ocad.d', root/'peer.ocad.d'
    try:
        mcp.call('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': 'native-loft', 'version': '1'}})
        shutil.copytree(SOURCE, doc)
        shutil.copytree(doc, peer)
        baseline, history = graph_source(doc), None

        def parity(tool, args):
            result = mcp.tool(tool, {'path': str(doc), **args})
            twin = agent.call(f'opencad.{tool}', {'path': str(peer), **args})
            assert twin.get('result') == result, twin
            assert canonical_digest(doc) == canonical_digest(peer)
            return result

        for step in case['lofts']:
            before, stable = canonical_digest(doc), digest(doc)
            state = parity('inspect_loft_creation', {})
            assert [s['group'] for s in state['sections']] == [0, 0, 0, 1, 1, 1]
            assert state['modes'] == (['new_body'] if history is None else ['join', 'cut'])
            create = json.loads((ROOT/'examples/agent/create_native_loft.json').read_text())['create']
            create.update(revision=state['revision'], mode=step['mode'], sections=[section(step['outline'], p) for p in step['sections']])
            pair = [section('block', 'low'), section('block', 'mid')]
            for key, value in [('document_id', 'doc:foreign'), ('revision', 'stale'), ('mode', 'intersect'), ('mode', 'join' if history is None else 'new_body'),
                               ('sections', []), ('sections', pair[:1]), ('sections', [pair[0], pair[0]]), ('sections', pair*3),
                               ('sections', [section('block', p) for p in ['low', 'top', 'mid']]), ('sections', [pair[0], section('bore', 'top')]),
                               ('sections', [{**pair[0], 'z': 0}, pair[1]]), ('sections', ['low', 'mid']), ('ruled', True), ('name', ' ')]:
                bad = {**create, key: value}
                mcp.tool('apply_loft_create', {'path': str(doc), 'create': bad}, error=True)
                assert 'error' in agent.call('opencad.apply_loft_create', {'path': str(peer), 'create': bad}), bad
                assert digest(doc) == stable and canonical_digest(peer) == before
            plan = parity('plan_loft_create', {'create': create})
            assert plan['feature_id'] == step['feature_id'] and digest(doc) == stable
            args = {'create': create} if history is None else {'create': create, 'history': history}
            history, after = parity('apply_loft_create', args)['history']['history'], canonical_digest(doc)
            for operation, wanted in [('undo', before), ('redo', after)]:
                result, twin = [agent.call(f'opencad.history_{operation}_document', {'path': str(p), 'history': history})['result'] for p in [doc, peer]]
                assert result == twin
                history = result['history']
                assert canonical_digest(doc) == wanted and canonical_digest(peer) == wanted

        assert source_problems(doc, case, baseline) == [], source_problems(doc, case, baseline)
        stl = root/'actual.stl'
        mcp.tool('export_document', {'path': str(doc), 'output': str(stl)})
        assert placed_problems(stl.read_bytes(), case) == [], (case, placed_problems(stl.read_bytes(), case))
        others = [other for other in CASES[:3] if other is not case]
        for wrong in others:
            assert source_problems(doc, wrong, baseline), wrong
        assert placed_problems(stl.read_bytes(), CASES[0] if case is CASES[1] else CASES[1])
        assert placed_problems(stl.read_bytes(), {**case, 'volume_mm3': 100})
        wrong = root/'wrong.ocad.d'
        shutil.copytree(doc, wrong)
        for mutation in ['order', 'operation', 'suppressed', 'sketch', 'parameter']:
            candidate = copy.deepcopy(graph_source(doc))
            node = next(n for n in candidate['features']['feature_nodes'] if n['id'] == 'feature:loft_1')
            if mutation == 'order':
                node['definition']['sections'].reverse()
            elif mutation == 'operation':
                node['definition']['operation'] = 'cut'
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
        mcp.tool('apply_loft_create', {'path': str(doc), 'create': create, 'history': history}, error=True)
        assert digest(doc) == saved
        if case is CASES[0]:
            task = next(t for t in json.loads(mcp_eval.TASKS.read_text())['tasks'] if t['id'] == 'create_native_loft')
            regen = subprocess.run([str(binary), 'regen', str(doc)], capture_output=True, text=True, check=True)
            graded = mcp_eval.check(task, doc, regen.stdout, binary, root)
            assert graded == (True, []), graded
            assert not mcp_eval.check(task, doc, regen.stdout)[0]
        return {'lofts': [step['feature_id'] for step in case['lofts']], 'mcp_requests': mcp.count, 'agent_requests': agent.count}
    finally:
        mcp.close()
        agent.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--musubicad', type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='musubicad-native-loft-') as folder:
        cases = []
        for i, case in enumerate(CASES):
            root = Path(folder)/str(i)
            root.mkdir()
            cases.append(exercise(args.musubicad.resolve(), root, case))
    print(json.dumps({'cases': cases, 'model_turns': 0, 'typed_mcp_agent_parity': True,
                      'readonly_atomic_refusal_history': True, 'independent_source_and_physics': True}))


if __name__ == '__main__':
    main()

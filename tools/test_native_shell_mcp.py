"""ADR-120 actual typed MCP/Agent shell creation, refusal, history and independent eval."""
import argparse
import copy
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import mcp_eval
from native_shell_eval import graph_source, placed_problems, source_problems
from test_cylindrical_draft_mcp import Client, canonical_digest, digest

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT/'examples/native_hole_stock.ocad.d'
FACES = ['top', 'bottom', '+x', '-x', '+y', '-y']
CASES = [(['top'], '2 mm', 2), (['+x', '-x'], '0.1 cm', 1), (['+y', 'top', '+x'], 'seat_depth / 2', 2)]


def exercise(binary, root, open_faces, thickness, thickness_mm):
    mcp, agent = Client(binary, 'mcp'), Client(binary, 'agent')
    doc, peer = root/'part.ocad.d', root/'peer.ocad.d'
    try:
        mcp.call('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': 'native-shell', 'version': '1'}})
        shutil.copytree(SOURCE, doc)
        shutil.copytree(doc, peer)
        baseline, before, stable = graph_source(doc), canonical_digest(doc), digest(doc)

        def parity(tool, args):
            result = mcp.tool(tool, {'path': str(doc), **args})
            twin = agent.call(f'opencad.{tool}', {'path': str(peer), **args})
            assert twin.get('result') == result, twin
            assert canonical_digest(doc) == canonical_digest(peer)
            return result

        state = parity('inspect_shell_creation', {})
        assert [f['face'] for f in state['faces']] == FACES
        create = json.loads((ROOT/'examples/agent/create_native_shell.json').read_text())['create']
        create.update(revision=state['revision'], open_faces=open_faces, thickness=thickness)
        for key, value in [('document_id', 'doc:foreign'), ('revision', 'stale'), ('open_faces', []), ('open_faces', ['top', 'top']),
                           ('open_faces', ['left']), ('open_faces', FACES), ('open_faces', [4]), ('thickness', '2'), ('thickness', '2 deg'),
                           ('thickness', 'seat_angle'), ('thickness', '0 mm'), ('thickness', '-2 mm'), ('thickness', '20 mm'),
                           ('kernel_face_id', 4), ('name', ' ')]:
            bad = {**create, key: value}
            mcp.tool('apply_shell_create', {'path': str(doc), 'create': bad}, error=True)
            assert 'error' in agent.call('opencad.apply_shell_create', {'path': str(peer), 'create': bad})
            assert digest(doc) == stable and canonical_digest(peer) == before
        plan = parity('plan_shell_create', {'create': create})
        assert plan['feature_id'] == 'feature:shell_1' and digest(doc) == stable
        result = parity('apply_shell_create', {'create': create})
        history, after = result['history']['history'], canonical_digest(doc)
        for operation, wanted in [('undo', before), ('redo', after)]:
            result, twin = [agent.call(f'opencad.history_{operation}_document', {'path': str(p), 'history': history})['result'] for p in [doc, peer]]
            assert result == twin
            history = result['history']
            assert canonical_digest(doc) == wanted and canonical_digest(peer) == wanted

        desired = {'feature_id': 'feature:shell_1', 'open_faces': open_faces, 'thickness': thickness, 'thickness_mm': thickness_mm}
        assert source_problems(doc, desired, baseline) == [], source_problems(doc, desired, baseline)
        stl = root/'actual.stl'
        mcp.tool('export_document', {'path': str(doc), 'output': str(stl)})
        assert placed_problems(stl.read_bytes(), desired) == [], (open_faces, placed_problems(stl.read_bytes(), desired))
        for wrong in [{'open_faces': ['bottom']}, {'open_faces': ['top', '-y']}, {'thickness_mm': thickness_mm*1.01}]:
            assert placed_problems(stl.read_bytes(), {**desired, **wrong}), wrong
        wrong = root/'wrong.ocad.d'
        shutil.copytree(doc, wrong)
        for mutation in ['reference', 'thickness', 'target', 'sketch', 'parameter']:
            candidate = copy.deepcopy(graph_source(doc))
            d = next(n for n in candidate['features']['feature_nodes'] if n['id'] == 'feature:shell_1')['definition']
            if mutation == 'reference':
                d['open_face_refs'] = d['open_face_refs'][1:]
            elif mutation == 'thickness':
                d['thickness_expr'] = '1.5 mm'
            elif mutation == 'target':
                d['target_feature'] = 'feature:sketch_base'
            elif mutation == 'sketch':
                candidate['sketches']['sketches'].pop()
            else:
                candidate['parameters']['parameters']['param:hole_x']['expr'] = '13 mm'
            for name, value in candidate.items():
                (wrong/'graph'/f'{name}.json').write_text(json.dumps(value))
            assert source_problems(wrong, desired, baseline), mutation

        saved = digest(doc)
        mcp.tool('apply_shell_create', {'path': str(doc), 'create': create, 'history': history}, error=True)
        assert digest(doc) == saved
        following = parity('inspect_shell_creation', {})
        assert following['suggested_feature_id'] == 'feature:shell_2'
        assert following['body'] is None and following['faces'] == []
        if thickness == '2 mm':
            task = next(t for t in json.loads(mcp_eval.TASKS.read_text())['tasks'] if t['id'] == 'create_native_shell')
            regen = subprocess.run([str(binary), 'regen', str(doc)], capture_output=True, text=True, check=True)
            graded = mcp_eval.check(task, doc, regen.stdout, binary, root)
            assert graded == (True, []), graded
            assert not mcp_eval.check(task, doc, regen.stdout)[0]
        return {'open_faces': open_faces, 'thickness_mm': thickness_mm, 'mcp_requests': mcp.count, 'agent_requests': agent.count}
    finally:
        mcp.close()
        agent.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--musubicad', type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='musubicad-native-shell-') as folder:
        cases = []
        for i, case in enumerate(CASES):
            root = Path(folder)/str(i)
            root.mkdir()
            cases.append(exercise(args.musubicad.resolve(), root, *case))
    print(json.dumps({'cases': cases, 'model_turns': 0, 'typed_mcp_agent_parity': True,
                      'readonly_atomic_refusal_history': True, 'independent_source_and_physics': True}))


if __name__ == '__main__':
    main()

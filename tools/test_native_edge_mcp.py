"""ADR-117/ADR-118 actual typed MCP/Agent creation, refusal, history and independent eval."""
import argparse
import copy
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import mcp_eval
from native_edge_eval import SIZES, graph_source, placed_problems, source_problems
from test_cylindrical_draft_mcp import Client, canonical_digest, digest

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT/'examples/native_hole_stock.ocad.d'
def edge(side): return {'type': 'top_edge', 'side': side}
def corner(name): return {'type': 'vertical_edge', 'corner': name}
def face(name): return {'type': 'face_perimeter', 'face': name}
ALL = [edge(s) for s in ['+x', '-x', '+y', '-y']]+[corner(c) for c in ['+x+y', '-x+y', '+x-y', '-x-y']]+[face(f) for f in ['top', 'bottom', '+x', '-x', '+y', '-y']]
CASES = [(edge('+x'), '2 mm', 2), (edge('-y'), 'seat_depth / 2', 2), (corner('-x+y'), '5 mm', 5), (face('top'), '3 mm', 3), (face('-x'), '0.1 cm', 1)]


def exercise(binary, root, cut, selection, size, size_mm):
    size_name, feature = SIZES[cut], f'feature:{cut}_1'
    mcp, agent = Client(binary, 'mcp'), Client(binary, 'agent')
    doc, peer = root/'part.ocad.d', root/'peer.ocad.d'
    try:
        mcp.call('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': f'native-{cut}', 'version': '1'}})
        shutil.copytree(SOURCE, doc)
        shutil.copytree(doc, peer)
        baseline, before, stable = graph_source(doc), canonical_digest(doc), digest(doc)

        def parity(tool, args):
            result = mcp.tool(tool, {'path': str(doc), **args})
            twin = agent.call(f'opencad.{tool}', {'path': str(peer), **args})
            assert twin.get('result') == result, twin
            assert canonical_digest(doc) == canonical_digest(peer)
            return result

        state = parity(f'inspect_{cut}_creation', {})
        assert [c['selection'] for c in state['choices']] == ALL
        create = json.loads((ROOT/'examples/agent'/f'create_native_{cut}.json').read_text())['create']
        create.update(revision=state['revision'], **{'selection': selection, size_name: size})
        for key, value in [('document_id', 'doc:foreign'), ('revision', 'stale'), ('selection', edge('top')), ('selection', face('left')), ('selection', corner('+y+x')),
                           ('selection', {**edge('+x'), 'kernel_edge_id': 4}), (size_name, '2'), (size_name, '2 deg'), (size_name, 'seat_angle'),
                           (size_name, '0 mm'), (size_name, '-2 mm'), (size_name, '31 mm'), ('cached_length', 1), ('name', ' ')]:
            bad = {**create, key: value}
            mcp.tool(f'apply_{cut}_create', {'path': str(doc), 'create': bad}, error=True)
            assert 'error' in agent.call(f'opencad.apply_{cut}_create', {'path': str(peer), 'create': bad})
            assert digest(doc) == stable and canonical_digest(peer) == before
        plan = parity(f'plan_{cut}_create', {'create': create})
        assert plan['feature_id'] == feature and len(plan['patch']['operations']) == 1+plan['adds_reference']
        assert digest(doc) == stable
        result = parity(f'apply_{cut}_create', {'create': create})
        history, after = result['history']['history'], canonical_digest(doc)
        for operation, wanted in [('undo', before), ('redo', after)]:
            result, twin = [agent.call(f'opencad.history_{operation}_document', {'path': str(p), 'history': history})['result'] for p in [doc, peer]]
            assert result == twin
            history = result['history']
            assert canonical_digest(doc) == wanted and canonical_digest(peer) == wanted

        desired = {'feature_id': feature, 'selection': selection, size_name: size, 'size_mm': size_mm}
        assert source_problems(doc, desired, baseline, cut) == [], source_problems(doc, desired, baseline, cut)
        stl = root/'actual.stl'
        mcp.tool('export_document', {'path': str(doc), 'output': str(stl)})
        assert placed_problems(stl.read_bytes(), desired, cut) == []
        # The grader rejects every other selection and a different size, and the other kind of cut.
        assert placed_problems(stl.read_bytes(), desired, 'chamfer' if cut == 'fillet' else 'fillet')
        for other in ALL:
            if other != selection:
                assert placed_problems(stl.read_bytes(), {**desired, 'selection': other}, cut), other
        assert placed_problems(stl.read_bytes(), {**desired, 'size_mm': size_mm*1.05}, cut)
        wrong = root/'wrong.ocad.d'
        shutil.copytree(doc, wrong)
        for mutation in ['reference', 'size', 'target', 'sketch', 'parameter']:
            candidate = copy.deepcopy(graph_source(doc))
            d = next(n for n in candidate['features']['feature_nodes'] if n['id'] == feature)['definition']
            if mutation == 'reference':
                name = 'edge_ref' if selection['type'] == 'top_edge' else 'face_ref'
                d[name] = 'ref:face:plate_bottom'
            elif mutation == 'size':
                d[f'{size_name}_expr'] = '1.5 mm'
            elif mutation == 'target':
                d['target_feature'] = 'feature:sketch_base'
            elif mutation == 'sketch':
                candidate['sketches']['sketches'].pop()
            else:
                candidate['parameters']['parameters']['param:hole_x']['expr'] = '13 mm'
            for name, value in candidate.items():
                (wrong/'graph'/f'{name}.json').write_text(json.dumps(value))
            assert source_problems(wrong, desired, baseline, cut), mutation

        saved = digest(doc)
        mcp.tool(f'apply_{cut}_create', {'path': str(doc), 'create': create, 'history': history}, error=True)
        assert digest(doc) == saved
        following = parity(f'inspect_{cut}_creation', {})
        assert following['suggested_feature_id'] == f'feature:{cut}_2'
        assert selection not in [c['selection'] for c in following['choices']]
        if size == '2 mm':
            task = next(t for t in json.loads(mcp_eval.TASKS.read_text())['tasks'] if t['id'] == f'create_native_{cut}')
            regen = subprocess.run([str(binary), 'regen', str(doc)], capture_output=True, text=True, check=True)
            graded = mcp_eval.check(task, doc, regen.stdout, binary, root)
            assert graded == (True, []), graded
            assert not mcp_eval.check(task, doc, regen.stdout)[0]
        return {'selection': selection, 'cut': cut, 'size_mm': size_mm, 'mcp_requests': mcp.count, 'agent_requests': agent.count}
    finally:
        mcp.close()
        agent.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--musubicad', type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='musubicad-native-edge-') as folder:
        cases = []
        for i, case in enumerate((cut, *case) for cut in SIZES for case in CASES):
            root = Path(folder)/str(i)
            root.mkdir()
            cases.append(exercise(args.musubicad.resolve(), root, *case))
    print(json.dumps({'cases': cases, 'model_turns': 0, 'typed_mcp_agent_parity': True,
                      'readonly_atomic_refusal_history': True, 'independent_source_and_physics': True}))


if __name__ == '__main__':
    main()

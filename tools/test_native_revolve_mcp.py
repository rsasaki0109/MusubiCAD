"""ADR-116 actual typed MCP/Agent creation, refusal, history and independent eval."""
import argparse
import copy
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import mcp_eval
from native_revolve_eval import graph_source, placed_problems, source_problems
from test_cylindrical_draft_mcp import Client, canonical_digest, digest

ROOT = Path(__file__).resolve().parents[1]
DATUM = {'type': 'datum', 'feature_id': 'feature:revolve_axis'}
UP = {'type': 'global', 'axis': 'Y', 'reversed': False}
DOWN = {'type': 'global', 'axis': 'Y', 'reversed': True}
CASES = [(DATUM, 'turn_angle', 90), (DATUM, '360 deg', 360), (UP, '120 deg', 120), (DOWN, '120 deg', 120)]


def exercise(binary, root, axis, angle, degrees, write_example=None):
    mcp, agent = Client(binary, 'mcp'), Client(binary, 'agent')
    doc, peer = root/'part.ocad.d', root/'peer.ocad.d'
    try:
        mcp.call('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': 'native-revolve', 'version': '1'}})
        mcp.tool('new_document', {'path': str(doc), 'kind': 'part', 'document_id': 'doc:native_revolve_profile', 'name': 'Native revolve profile'})
        patch = json.loads((ROOT/'examples/agent/create_native_revolve_profile_patch.json').read_text())
        assert mcp.tool('patch_apply', {'path': str(doc), 'patch': patch})['verification']['passed'] is True
        if write_example is not None:
            assert not write_example.exists(), 'refuse overwriting an example'
            shutil.copytree(doc, write_example)
        shutil.copytree(doc, peer)
        baseline, before, stable = graph_source(doc), canonical_digest(doc), digest(doc)

        def parity(tool, args):
            result = mcp.tool(tool, {'path': str(doc), **args})
            twin = agent.call(f'opencad.{tool}', {'path': str(peer), **args})
            assert twin.get('result') == result, twin
            assert canonical_digest(doc) == canonical_digest(peer)
            return result

        state = parity('inspect_revolve_creation', {})
        assert [c['axis'] for c in state['choices']] == [UP, DOWN, DATUM]
        create = json.loads((ROOT/'examples/agent/create_native_revolve.json').read_text())['create']
        create.update(revision=state['revision'], axis=axis, angle=angle)
        for key, value in [('document_id', 'doc:foreign'), ('revision', 'stale'), ('sketch_feature', 'feature:revolve_axis'),
                           ('profile_ref', 'profile:loop:9'), ('axis', {**UP, 'axis': 'X'}), ('axis', {**UP, 'origin_m': [0, 0, 0]}),
                           ('angle', '90'), ('angle', '90 mm'), ('angle', 'axis_u'), ('angle', '0 deg'), ('angle', '361 deg'),
                           ('cached_radius', 1), ('name', ' ')]:
            bad = {**create, key: value}
            mcp.tool('apply_revolve_create', {'path': str(doc), 'create': bad}, error=True)
            assert 'error' in agent.call('opencad.apply_revolve_create', {'path': str(peer), 'create': bad})
            assert digest(doc) == stable and canonical_digest(peer) == before
        plan = parity('plan_revolve_create', {'create': create})
        assert plan['feature_id'] == 'feature:revolve_1' and len(plan['patch']['operations']) == 1
        assert digest(doc) == stable
        result = parity('apply_revolve_create', {'create': create})
        history, after = result['history']['history'], canonical_digest(doc)
        for operation, wanted in [('undo', before), ('redo', after)]:
            result, twin = [agent.call(f'opencad.history_{operation}_document', {'path': str(p), 'history': history})['result'] for p in [doc, peer]]
            assert result == twin
            history = result['history']
            assert canonical_digest(doc) == wanted and canonical_digest(peer) == wanted

        desired = {'feature_id': 'feature:revolve_1', 'axis': axis, 'angle': angle, 'degrees': degrees}
        assert source_problems(doc, desired, baseline) == []
        stl = root/'actual.stl'
        mcp.tool('export_document', {'path': str(doc), 'output': str(stl)})
        assert placed_problems(stl.read_bytes(), desired) == []
        # The grader rejects the same shape about another axis or direction.
        for other in [DATUM, UP, DOWN]:
            if other != axis and degrees != 360:
                assert placed_problems(stl.read_bytes(), {**desired, 'axis': other}), other
        wrong = root/'wrong.ocad.d'
        shutil.copytree(doc, wrong)
        for mutation in ['axis', 'angle', 'target', 'sketch', 'parameter']:
            candidate = copy.deepcopy(graph_source(doc))
            d = next(n for n in candidate['features']['feature_nodes'] if n['id'] == 'feature:revolve_1')['definition']
            if mutation == 'axis':
                d['axis_feature'] = None if axis == DATUM else 'feature:revolve_axis'
            elif mutation == 'angle':
                d['angle_expr'] = '1 rad'
            elif mutation == 'target':
                d['operation'] = 'join'
            elif mutation == 'sketch':
                candidate['sketches']['sketches'][0]['entities'][0]['x'] = '16 mm'
            else:
                candidate['parameters']['parameters']['param:axis_u']['expr'] = '6 mm'
            for name, value in candidate.items():
                (wrong/'graph'/f'{name}.json').write_text(json.dumps(value))
            assert source_problems(wrong, desired, baseline), mutation

        saved = digest(doc)
        mcp.tool('apply_revolve_create', {'path': str(doc), 'create': create, 'history': history}, error=True)
        assert digest(doc) == saved
        assert parity('inspect_revolve_creation', {})['choices'] == []
        if angle == 'turn_angle':
            task = next(t for t in json.loads(mcp_eval.TASKS.read_text())['tasks'] if t['id'] == 'create_native_revolve')
            regen = subprocess.run([str(binary), 'regen', str(doc)], capture_output=True, text=True, check=True)
            if write_example is None:
                graded = mcp_eval.check(task, doc, regen.stdout, binary, root)
                assert graded == (True, []), graded
                assert not mcp_eval.check(task, doc, regen.stdout)[0]
        # MCAD-P17-067: change the angle of the made revolve.
        tree = parity('list_features', {})

        def turn(expr):
            return {'revision': tree['revision'], 'edit': {'operation': 'set_expression', 'id': 'feature:revolve_1', 'field': 'revolve_angle', 'expr': expr}}
        for wrong in ['120', '120 mm', '-120 deg', '361 deg']:
            mcp.tool('apply_feature_edit', {'path': str(doc), **turn(wrong)}, error=True)
            assert digest(doc) == saved, wrong
        parity('apply_feature_edit', turn('120 deg'))
        mcp.tool('export_document', {'path': str(doc), 'output': str(stl)})
        assert placed_problems(stl.read_bytes(), {**desired, 'degrees': 120}) == []
        return {'axis': axis, 'degrees': degrees, 'mcp_requests': mcp.count, 'agent_requests': agent.count}
    finally:
        mcp.close()
        agent.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--musubicad', type=Path, required=True)
    parser.add_argument('--write-example', type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='musubicad-native-revolve-') as folder:
        cases = []
        for i, case in enumerate(CASES):
            root = Path(folder)/str(i)
            root.mkdir()
            cases.append(exercise(args.musubicad.resolve(), root, *case, write_example=args.write_example if i == 0 else None))
    print(json.dumps({'cases': cases, 'model_turns': 0, 'typed_mcp_agent_parity': True,
                      'readonly_atomic_refusal_history': True, 'independent_source_and_physics': True}))


if __name__ == '__main__':
    main()

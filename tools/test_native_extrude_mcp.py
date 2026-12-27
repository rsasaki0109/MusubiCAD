"""ADR-128 actual typed MCP/Agent extrude join and cut, refusal, history and independent eval."""
import argparse
import copy
import json
import math
from pathlib import Path
import shutil
import subprocess
import tempfile
import mcp_eval
from native_extrude_eval import graph_source, placed_problems, source_problems
from sketch_creation_eval import triangles, volume as mesh_volume
from test_cylindrical_draft_mcp import Client, canonical_digest, digest

ROOT = Path(__file__).resolve().parents[1]
RECIPE = json.loads((ROOT/'examples/agent/create_native_extrudes.json').read_text())
STEPS = [{'feature_id': e['id'], 'outline': e['sketch_feature'].removeprefix('feature:'), 'mode': e.get('mode', 'new_body'),
          'length_expr': e['length_expr']} for e in RECIPE['edits']]


def exercise(binary, root):
    mcp, agent = Client(binary, 'mcp'), Client(binary, 'agent')
    doc, peer, stl = root/'part.ocad.d', root/'peer.ocad.d', root/'actual.stl'
    try:
        mcp.call('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': 'native-extrude', 'version': '1'}})
        shutil.copytree(ROOT/RECIPE['source'], doc)
        shutil.copytree(doc, peer)
        baseline, history, states, meshes = graph_source(doc), None, [canonical_digest(doc)], []

        def parity(tool, args):
            result = mcp.tool(tool, {'path': str(doc), **args})
            twin = agent.call(f'opencad.{tool}', {'path': str(peer), **args})
            assert twin.get('result') == result, twin
            assert canonical_digest(doc) == canonical_digest(peer)
            return result

        for i, edit in enumerate(RECIPE['edits']):
            stable, tree = digest(doc), parity('list_features', {})
            assert tree['suggested_extrude_id'] == 'feature:extrude_1'
            row = next(r for r in tree['rows'] if r['id'] == edit['sketch_feature'])
            assert row['closed_profiles'] == [edit['profile_ref']], row
            bad = [('mode', 'intersect'), ('mode', None), ('length_expr', '0 mm'), ('length_expr', '5'), ('profile_ref', 'profile:absent'),
                   ('sketch_feature', 'feature:top_plane'), ('id', 'feature:block_low'), ('taper', '5 deg')]
            bad += [('mode', 'join'), ('mode', 'cut')] if i == 0 else [('sketch_feature', 'feature:block_top')]
            for key, value in bad:
                args = {'revision': tree['revision'], 'edit': {**edit, key: value}}
                mcp.tool('apply_feature_edit', {'path': str(doc), **args}, error=True)
                assert 'error' in agent.call('opencad.apply_feature_edit', {'path': str(peer), **args}), args
                assert digest(doc) == stable and canonical_digest(peer) == states[-1]
            mcp.tool('apply_feature_edit', {'path': str(doc), 'revision': 'stale', 'edit': edit}, error=True)
            args = {'revision': tree['revision'], 'edit': edit}
            plan = parity('plan_feature_edit', args)
            assert digest(doc) == stable and plan['edit'] == edit
            volumes = [0, *RECIPE['expected_volumes_mm3']]
            assert abs(plan['evidence']['volume_m3']*1e9-volumes[i+1]) < 1e-4
            if i == 0:
                assert 'combination' not in plan
            else:
                combination = plan['combination']
                assert combination['target_feature'] == RECIPE['edits'][i-1]['id'] and combination['target_name'] == RECIPE['edits'][i-1]['name']
                assert abs(combination['changed_volume_m3']*1e9-abs(volumes[i+1]-volumes[i])) < 1e-4
            history = parity('apply_feature_edit', args if history is None else {**args, 'history': history})['history']['history']
            states.append(canonical_digest(doc))
            mcp.tool('export_document', {'path': str(doc), 'output': str(stl)})
            meshes.append(stl.read_bytes())
            assert source_problems(doc, {'extrudes': STEPS[:i+1]}, baseline) == []

        for i, mesh in enumerate(meshes):
            for j in range(3):
                assert (placed_problems(mesh, {'extrudes': STEPS[:j+1]}) == []) == (i == j), (i, j, placed_problems(mesh, {'extrudes': STEPS[:j+1]}))
        for operation, wanted in [('undo', states[2]), ('undo', states[1]), ('undo', states[0]), ('redo', states[1]), ('redo', states[2]), ('redo', states[3])]:
            result, twin = [agent.call(f'opencad.history_{operation}_document', {'path': str(p), 'history': history})['result'] for p in [doc, peer]]
            assert result == twin
            history = result['history']
            assert canonical_digest(doc) == wanted and canonical_digest(peer) == wanted

        # A bore through all: 64 pi mm2 from a 1200 mm2 block, also after it grows past 1 m.
        through = root/'through.ocad.d'
        shutil.copytree(ROOT/RECIPE['source'], through)
        bore = {k: v for k, v in RECIPE['edits'][2].items() if k != 'length_expr'}
        bore.update(sketch_feature='feature:bore_low', profile_ref='profile:circle:ent:low_circle', through_all=True)
        for edit in [RECIPE['edits'][0], bore]:
            revision = mcp.tool('list_features', {'path': str(through)})['revision']
            for bad in [{**bore, 'length_expr': '5 mm'}, {**bore, 'mode': 'join'}, {**bore, 'through_all': False}]:
                mcp.tool('plan_feature_edit', {'path': str(through), 'revision': revision, 'edit': bad}, error=True)
            mcp.tool('apply_feature_edit', {'path': str(through), 'revision': revision, 'edit': edit})
        parameters = through/'graph/parameters.json'
        for height in [15, 2500]:
            data = json.loads(parameters.read_text())
            data['parameters']['param:mid_height']['expr'] = f'{height} mm'
            parameters.write_text(json.dumps(data))
            regen = subprocess.run([str(binary), 'export', str(through), str(stl)], capture_output=True, text=True)
            assert regen.returncode == 0, regen.stderr
            volume = mesh_volume(triangles(stl.read_bytes()))*1e9
            assert abs(volume/((1200-64*math.pi)*height)-1) < 2e-3, volume

        # A 20 x 24 boss outline at 15 mm, cut upwards or downwards from its plane in a 40 mm block.
        turned = root/'turned.ocad.d'
        shutil.copytree(ROOT/RECIPE['source'], turned)
        def plan_turned(edit, error=False):
            revision = mcp.tool('list_features', {'path': str(turned)})['revision']
            return mcp.tool('plan_feature_edit', {'path': str(turned), 'revision': revision, 'edit': edit}, error=error)
        block = {**RECIPE['edits'][0], 'length_expr': 'top_height'}
        mcp.tool('apply_feature_edit', {'path': str(turned), 'revision': mcp.tool('list_features', {'path': str(turned)})['revision'], 'edit': block})
        pocket = {**bore, 'sketch_feature': 'feature:bore_mid', 'profile_ref': 'profile:circle:ent:mid_circle'}
        sides = {'through_all': False, 'length_expr': '4 mm', 'symmetric': True}
        for way, depth in [({}, 15), ({'reversed': True}, 25), (sides, 8), ({'through_all': False, 'length_expr': '4 mm', 'back_length_expr': '3 mm'}, 7), ({'symmetric': True}, 40)]:
            plan = plan_turned({**pocket, **way})
            assert abs(plan['combination']['changed_volume_m3']*1e9/(25*math.pi*depth)-1) < 1e-6, plan
        revision = mcp.tool('list_features', {'path': str(turned)})['revision']
        mcp.tool('apply_feature_edit', {'path': str(turned), 'revision': revision, 'edit': pocket})
        def row():
            return next(r for r in mcp.tool('list_features', {'path': str(turned)})['rows'] if r['id'] == pocket['id'])
        assert row()['extent'] == {'through_all': True}, row()
        def extent(value):
            return {'operation': 'set_extent', 'id': pocket['id'], 'extent': value}
        for value, depth in [({'through_all': True, 'symmetric': True}, 40), ({'length_expr': '6 mm', 'reversed': True}, 6)]:
            revision = mcp.tool('list_features', {'path': str(turned)})['revision']
            made = mcp.tool('apply_feature_edit', {'path': str(turned), 'revision': revision, 'edit': extent(value)})
            assert abs(made['evidence']['volume_m3']*1e9/((1200*40)-25*math.pi*depth)-1) < 1e-6, made
            assert row()['extent'] == value, row()
        plan_turned(extent({'length_expr': '6 mm', 'sideways': True}), error=True)
        mcp.tool('apply_feature_edit', {'path': str(turned), 'revision': mcp.tool('list_features', {'path': str(turned)})['revision'],
                                        'edit': {'operation': 'suppress', 'id': pocket['id'], 'suppressed': True}})
        pocket = {**pocket, 'id': 'feature:second_pocket'}
        for refused in [{'reversed': 'yes'}, {'symmetric': True, 'reversed': True}, {**sides, 'reversed': True}, {**sides, 'back_length_expr': '3 mm'}, {'back_length_expr': '3 mm'}]:
            plan_turned({**pocket, **refused}, error=True)

        case, wrong = {'extrudes': STEPS}, root/'wrong.ocad.d'
        shutil.copytree(doc, wrong)
        for mutation in ['length', 'operation', 'target', 'suppressed', 'sketch']:
            candidate = copy.deepcopy(graph_source(doc))
            node = next(n for n in candidate['features']['feature_nodes'] if n['id'] == 'feature:bore')
            if mutation == 'length':
                node['definition']['length_expr'] = '29 mm'
            elif mutation == 'operation':
                node['definition']['operation'] = 'join'
            elif mutation == 'target':
                node['definition']['target_feature'] = 'feature:block'
            elif mutation == 'suppressed':
                node['suppressed'] = True
            else:
                candidate['sketches']['sketches'].pop()
            for name, value in candidate.items():
                (wrong/'graph'/f'{name}.json').write_text(json.dumps(value))
            assert source_problems(wrong, case, baseline), mutation
        task = next(t for t in json.loads(mcp_eval.TASKS.read_text())['tasks'] if t['id'] == 'create_native_extrudes')
        assert task['expected_native_extrude'] == case
        regen = subprocess.run([str(binary), 'regen', str(doc)], capture_output=True, text=True, check=True)
        graded = mcp_eval.check(task, doc, regen.stdout, binary, root)
        assert graded == (True, []), graded
        assert not mcp_eval.check(task, doc, regen.stdout)[0]
        return {'steps': len(STEPS), 'mcp_requests': mcp.count, 'agent_requests': agent.count}
    finally:
        mcp.close()
        agent.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--musubicad', type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='musubicad-native-extrude-') as folder:
        report = exercise(args.musubicad.resolve(), Path(folder))
    print(json.dumps({**report, 'model_turns': 0, 'typed_mcp_agent_parity': True,
                      'readonly_atomic_refusal_history': True, 'independent_source_and_physics': True}))


if __name__ == '__main__':
    main()

# Review a proposal

MCAD-P17-074, [ADR-154](../adr/ADR-154-review-a-proposal-in-the-app.md). A proposal is a
`DesignPatch`, usually written by an AI agent.

| Rust | Agent method | Tauri command |
| --- | --- | --- |
| `proposal::review_document_proposal(path, request)` | `opencad.review_proposal` | `review_proposal_cmd` |
| `proposal::apply_document_proposal(path, request, history)` | `opencad.apply_proposal` | `apply_proposal_cmd` |

The review writes nothing. Its `request` has `document_id`, `revision` (from
`opencad.list_features`) and `source`: `{"type": "file", "path": "proposal.json"}` or
`{"type": "text", "text": "{…}"}` with the JSON of the patch. It returns:

- `patch`: the patch that was judged, with its `intent` and `rationale`;
- `problems`: why it cannot be applied, empty when it can;
- `shape`: `unchanged_mm3`, `added_mm3`, `removed_mm3` and `views`, as in the
  [comparison with a version](version-compare.md); without it, `shape_unavailable` says why;
- `changes` and `other_changes`: changed parameters and features in words, and the
  number of further differences;
- `conditions`: the [conditions](assertions.md#conditions-in-the-app-mcad-p17-073) of the
  changed part;
- `removed_conditions`: conditions the proposal drops or replaces, judged on the
  changed part;
- `effects`: each promised `effect`, whether it `passed`, and a `message`;
- `warnings`: findings the proposal brings that do not stop it.

To apply it, send `document_id`, `revision` and the returned `patch` as `request`. The
proposal is judged again and refused if it has a problem or the document changed.

To try it, open a copy of `examples/robot_joint_actuator.ocad.d`, press **Open a file…**
under **Review a proposal** and choose `examples/agent/review_robot_joint_patch.json`. It
raises the bearing tower by 10 mm and keeps both of its promises.

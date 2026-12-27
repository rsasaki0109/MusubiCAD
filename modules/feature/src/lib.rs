//! Feature tree and regeneration pipeline.

pub mod cache;
pub mod chamfer;
pub mod edge_discover;
pub mod extrude;
pub mod face_discover;
pub mod feature;
pub mod fillet;
pub mod graph_derive;
pub mod helix_sweep;
pub mod hole;
pub mod idle_cut;
pub mod imported;
pub mod inspect;
pub mod loft;
pub mod param_apply;
pub mod pattern;
pub mod regenerate;
pub mod registry;
pub mod revolve;
pub mod rib;
pub mod tapered_rib;
pub use tapered_rib::{TaperedRibEnds, TaperedRibFeature, TaperedRibFeatureExecutor};
pub mod shell;
pub mod sketch_bridge;
pub mod sketch_feature;
pub mod standard_hole;
pub mod sweep;
pub mod topo_resolve;
pub mod values;

pub use cache::{CachedFeature, RegenerationCache};
pub use chamfer::{ChamferFeature, ChamferFeatureExecutor};
pub use extrude::{through_all_length, ExtrudeFeature, ExtrudeFeatureExecutor};
pub use feature::{Feature, FeatureDefinition, FeatureNode, FeatureOutput, RegenContext};
pub use fillet::{FilletFeature, FilletFeatureExecutor, FilletRadiusLaw};
pub use graph_derive::derive_feature_graph;
pub use helix_sweep::{HelixSweepFeature, HelixSweepFeatureExecutor};
pub use hole::{HoleFeature, HoleFeatureExecutor};
pub use imported::{ImportedSolidExecutor, ImportedSolidFeature};
pub mod imported_mesh;
pub use imported_mesh::{ImportedMeshExecutor, ImportedMeshFeature};
pub use inspect::{RegenerationFailure, RegenerationInspection};
pub use loft::{LoftFeature, LoftFeatureExecutor, LoftSection};
pub use param_apply::{apply_parameters, sketch_solve_state};
pub use pattern::{
    CircularPatternFeature, CircularPatternFeatureExecutor, LinearPatternFeature,
    LinearPatternFeatureExecutor, MirrorPatternFeature, MirrorPatternFeatureExecutor,
    PatternOperation,
};
pub use regenerate::{
    bearing_carrier, bracket_base_plate, bracket_boss_join, bracket_edge_fillet, bracket_face_pin,
    bracket_hole_ring, bracket_hole_row, bracket_pin_mirror, bracket_pin_ring, bracket_pin_row,
    bracket_semantic_refs, bracket_with_hole, bracket_with_top_chamfer, bracket_with_top_fillet,
    revolve_bushing, revolve_sector, robot_arm_base, robot_arm_forearm, robot_arm_gripper,
    robot_arm_upper_arm, robot_joint_actuator_housing, six_axis_hand, six_axis_turntable,
    six_axis_wrist, PartModel, RegenReport, RegenerationStage, RegenerationTrace,
};
pub use registry::FeatureRegistry;
pub use revolve::{RevolveFeature, RevolveFeatureExecutor};
pub use rib::{RibFeature, RibFeatureExecutor};
pub use shell::{ShellFeature, ShellFeatureExecutor, SHELL_MIN_THICKNESS_M};
pub use sketch_bridge::{
    extrude_direction_for_sketch, path_to_solved, placement_from_workplane, prepare_sketch,
    profile_to_solved, profile_to_solved_with_context, resolve_sketch_profile,
    uses_face_local_workplane,
};
pub use sketch_feature::{SketchFeature, SketchFeatureDef};
pub use standard_hole::{
    ClearanceFit, HoleStandard, MetricSize, StandardHoleDimensions, StandardHoleFeature,
    StandardHoleFeatureExecutor, ThreadRepresentation,
};
pub use sweep::{SweepFeature, SweepFeatureExecutor};

pub mod nominal_metric_thread;
pub use nominal_metric_thread::{
    NominalMetricThreadFeature, NominalMetricThreadFeatureExecutor, NominalThreadEnds,
    NominalThreadRepresentation,
};
pub mod cylindrical_draft;
pub mod datum;
pub mod draft;
pub use cylindrical_draft::{CylindricalDraftFeature, CylindricalDraftFeatureExecutor};
pub use draft::{DraftFeature, DraftFeatureExecutor};

pub mod body_boolean;
pub use body_boolean::BodyBooleanFeature;

pub mod projected_sketch;
pub use projected_sketch::{CurveProjection, ProjectedSketchFeature};

pub mod seated_standard_hole;
pub use seated_standard_hole::{
    SeatedStandardHoleFeature, SeatedStandardHoleFeatureExecutor, StandardHoleSeat,
};

pub mod faceted_circular_fillet;
pub use faceted_circular_fillet::{
    FacetedCircularFilletFeature, FacetedCircularFilletFeatureExecutor, FacetedFilletQuality,
    FacetedFilletRepresentation, FacetedFilletVerification,
};

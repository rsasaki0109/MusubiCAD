//! Assembly regeneration: resolve child parts, apply placements, build compound scene.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use opencad_core::{DocumentId, InstanceId, OpenCadError, Result};
use opencad_feature::{FeatureRegistry, PartModel};
use opencad_geometry::{
    BoundingBox, GeometryKernel, KernelBody, MassProperties, MeshSet, RigidTransform,
    TessellationSettings,
};
use opencad_graph::ParamGraph;
use serde::{Deserialize, Serialize};

use crate::component::{Component, ComponentSourceKind};
use crate::library_resolve::{LibraryLeafSource, LibraryResolver};
use crate::model::AssemblyModel;
use crate::pattern::expand_patterns;

const DEFAULT_DENSITY_KG_PER_M3: f64 = 2700.0;
pub const DEFAULT_INTERFERENCE_BOUNDS_TOLERANCE_M: f64 = 1e-9;
pub const DEFAULT_INTERFERENCE_VOLUME_TOLERANCE_M3: f64 = 1e-12;

/// Child part payload resolved from disk.
#[derive(Debug, Clone)]
pub struct ChildPart {
    pub doc_id: DocumentId,
    pub parameters: ParamGraph,
    pub part: PartModel,
    pub semantic_refs: Vec<opencad_geometry::TopoRef>,
}

/// Child document resolved from disk (part or nested assembly).
#[derive(Debug, Clone)]
pub enum ResolvedChild {
    /// Source graph revision supplied by the owning file/application loader.
    Versioned {
        revision: String,
        child: Box<ResolvedChild>,
    },
    Part(Box<ChildPart>),
    Assembly {
        model: Box<AssemblyModel>,
        doc_id: DocumentId,
    },
}

impl ResolvedChild {
    pub fn with_revision(self, revision: String) -> Self {
        Self::Versioned {
            revision,
            child: Box::new(self),
        }
    }
}

/// Mechanical leaf identity is structured; local IDs are never treated as global.
#[derive(Debug, Clone, PartialEq)]
pub struct ScopedLeaf {
    pub instance_path: Vec<InstanceId>,
    pub source_doc: DocumentId,
    pub source_revision: String,
    pub source_path: PathBuf,
    pub component: opencad_core::ComponentId,
    pub placement: RigidTransform,
    pub body: KernelBody,
    /// Library entry and pinned revision, for leaves of library components.
    pub library: Option<LibraryLeafSource>,
    /// Findings that do not fail the part, such as a cut that misses its body.
    pub warnings: Vec<opencad_core::ValidationMessage>,
}

/// Per-instance regeneration outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstanceRegenStatus {
    Ok,
    Failed(String),
}

/// Result of one placed instance after regeneration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceRegenResult {
    pub instance_id: InstanceId,
    pub status: InstanceRegenStatus,
    pub body: Option<KernelBody>,
}

/// Aggregated assembly scene after static regeneration.
#[derive(Debug, Clone, PartialEq)]
pub struct AssemblyScene {
    pub leaves: Vec<ScopedLeaf>,
    pub articulated: bool,
    pub context_dof: Option<i32>,
    pub instances: Vec<InstanceRegenResult>,
    pub compound_body: Option<KernelBody>,
    pub bounding_box: Option<BoundingBox>,
    pub mass: Option<MassProperties>,
}

/// Summary returned to CLI / tests.
#[derive(Debug, Clone, PartialEq)]
pub struct AssemblyRegenReport {
    pub instances: Vec<InstanceRegenResult>,
    pub instance_count: usize,
    pub successful_instances: usize,
    pub scene: AssemblyScene,
    pub mate_solve: Option<crate::solve::AssemblySolveReport>,
    /// Remaining assembly degrees of freedom: the mate solver's estimate, or
    /// six per movable instance when the assembly has no mates.
    pub dof: i32,
}

/// Pair of placed instances whose common solid volume exceeds the requested tolerance.
#[derive(Debug, Clone, PartialEq)]
pub struct AssemblyInterference {
    pub first: InstanceId,
    pub second: InstanceId,
    pub common_volume_m3: f64,
    pub first_path: Option<Vec<InstanceId>>,
    pub second_path: Option<Vec<InstanceId>>,
}

/// Explicit geometric tolerances for assembly interference detection.
///
/// Bounds that overlap by no more than `bounds_tolerance_m` are treated as
/// contact. An exact Boolean intersection is reported only when its volume is
/// strictly greater than `volume_tolerance_m3`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AssemblyInterferenceTolerance {
    /// Linear broad-phase tolerance in meters.
    pub bounds_tolerance_m: f64,
    /// Exact common-solid threshold in cubic meters.
    pub volume_tolerance_m3: f64,
}

impl Default for AssemblyInterferenceTolerance {
    fn default() -> Self {
        Self {
            bounds_tolerance_m: DEFAULT_INTERFERENCE_BOUNDS_TOLERANCE_M,
            volume_tolerance_m3: DEFAULT_INTERFERENCE_VOLUME_TOLERANCE_M3,
        }
    }
}

impl AssemblyInterferenceTolerance {
    pub fn validate(&self) -> Result<()> {
        for (name, value) in [
            ("bounds_tolerance_m", self.bounds_tolerance_m),
            ("volume_tolerance_m3", self.volume_tolerance_m3),
        ] {
            if !value.is_finite() || value <= 0.0 {
                return Err(OpenCadError::validation(format!(
                    "assembly interference tolerance '{name}' must be finite and strictly positive"
                )));
            }
        }
        Ok(())
    }
}

/// Detect solid interference using exact kernel boolean intersection.
pub fn detect_interferences<K: GeometryKernel>(
    kernel: &K,
    scene: &AssemblyScene,
    volume_tolerance_m3: f64,
) -> Result<Vec<AssemblyInterference>> {
    detect_interferences_with_tolerance(
        kernel,
        scene,
        AssemblyInterferenceTolerance {
            volume_tolerance_m3,
            ..AssemblyInterferenceTolerance::default()
        },
    )
}

/// Detect solid interference with explicit linear and volumetric tolerances.
pub fn detect_interferences_with_tolerance<K: GeometryKernel>(
    kernel: &K,
    scene: &AssemblyScene,
    tolerance: AssemblyInterferenceTolerance,
) -> Result<Vec<AssemblyInterference>> {
    tolerance.validate()?;
    if scene.articulated && scene.instances.iter().any(|i| i.body.is_none()) {
        return Err(OpenCadError::validation(
            "articulated interference requires every body",
        ));
    }
    let mut bodies: Vec<(Vec<InstanceId>, &KernelBody)> = if scene.articulated {
        scene
            .leaves
            .iter()
            .map(|leaf| (leaf.instance_path.clone(), &leaf.body))
            .collect()
    } else {
        scene
            .instances
            .iter()
            .filter_map(|i| i.body.as_ref().map(|b| (vec![i.instance_id.clone()], b)))
            .collect()
    };
    bodies.sort_by(|a, b| {
        a.0.iter()
            .map(|id| id.as_str())
            .cmp(b.0.iter().map(|id| id.as_str()))
    });
    // Once for each body, not for each pair (MCAD-P17-059).
    let bounds: Vec<BoundingBox> = if bodies.len() < 2 {
        Vec::new()
    } else {
        bodies
            .iter()
            .map(|(_, body)| kernel.bounding_box(body))
            .collect::<Result<_>>()?
    };
    let mut result = Vec::new();
    for first_index in 0..bodies.len() {
        for second_index in first_index + 1..bodies.len() {
            let (first, first_body) = &bodies[first_index];
            let (second, second_body) = &bodies[second_index];
            if let Some(volume) = interference_volume_within(
                kernel,
                (first_body, &bounds[first_index]),
                (second_body, &bounds[second_index]),
                tolerance,
            )? {
                result.push(AssemblyInterference {
                    first: first[0].clone(),
                    second: second[0].clone(),
                    common_volume_m3: volume,
                    first_path: scene.articulated.then(|| first.clone()),
                    second_path: scene.articulated.then(|| second.clone()),
                });
            }
        }
    }
    Ok(result)
}

/// Common volume of two placed bodies when it exceeds the tolerance, or
/// `None` when they are separated or only touch.  Bounds that overlap by no
/// more than `bounds_tolerance_m` skip the exact Boolean.
pub(crate) fn interference_volume<K: GeometryKernel>(
    kernel: &K,
    first: &KernelBody,
    second: &KernelBody,
    tolerance: AssemblyInterferenceTolerance,
) -> Result<Option<f64>> {
    let first_bounds = kernel.bounding_box(first)?;
    let second_bounds = kernel.bounding_box(second)?;
    interference_volume_within(
        kernel,
        (first, &first_bounds),
        (second, &second_bounds),
        tolerance,
    )
}

/// [`interference_volume`] of bodies whose bounds are known.
fn interference_volume_within<K: GeometryKernel>(
    kernel: &K,
    (first, first_bounds): (&KernelBody, &BoundingBox),
    (second, second_bounds): (&KernelBody, &BoundingBox),
    tolerance: AssemblyInterferenceTolerance,
) -> Result<Option<f64>> {
    let separated = (0..3).any(|axis| {
        first_bounds.max[axis] <= second_bounds.min[axis] + tolerance.bounds_tolerance_m
            || second_bounds.max[axis] <= first_bounds.min[axis] + tolerance.bounds_tolerance_m
    });
    if separated {
        return Ok(None);
    }
    let volume = kernel.intersection_volume(first, second)?;
    Ok((volume > tolerance.volume_tolerance_m3).then_some(volume))
}

pub fn resolve_component_path(assembly_root: &Path, source_path: &str) -> PathBuf {
    assembly_root.join(source_path)
}

/// Resolve and validate a component path against an existing assembly root.
///
/// The lexical path must be relative, and the canonical child must remain
/// inside the canonical assembly root so symlinked children cannot escape the
/// document directory.
pub fn validate_component_path(assembly_root: &Path, source_path: &str) -> Result<PathBuf> {
    crate::component::Component::validate_source_path(source_path)?;
    let canonical_root = fs::canonicalize(assembly_root).map_err(|err| {
        OpenCadError::not_found(format!(
            "assembly root '{}' is not accessible: {err}",
            assembly_root.display()
        ))
    })?;
    let joined = resolve_component_path(assembly_root, source_path);
    let canonical_child = fs::canonicalize(&joined).map_err(|err| {
        OpenCadError::not_found(format!(
            "child document '{}' not found at '{}': {err}",
            source_path,
            joined.display()
        ))
    })?;
    if !canonical_child.starts_with(&canonical_root) {
        return Err(OpenCadError::validation(format!(
            "child document '{}' resolves outside assembly root '{}'",
            source_path,
            canonical_root.display()
        )));
    }
    Ok(canonical_child)
}

/// Regenerate an assembly without a library table. Library components fail
/// per instance; use [`regenerate_assembly_with_libraries`] to resolve them.
pub fn regenerate_assembly<K: GeometryKernel>(
    model: &AssemblyModel,
    assembly_doc_id: &DocumentId,
    assembly_root: &Path,
    kernel: &K,
    registry: &FeatureRegistry,
    load_child: &mut dyn FnMut(&Path) -> Result<ResolvedChild>,
) -> Result<AssemblyRegenReport> {
    regenerate_assembly_with_libraries(
        model,
        assembly_doc_id,
        assembly_root,
        kernel,
        registry,
        load_child,
        None,
    )
}

/// Regenerate an assembly, resolving `LibraryPart` components through
/// `libraries` (ADR-113). Each library entry is pinned, identity-checked and
/// hash-verified before its path is handed to `load_child`.
pub fn regenerate_assembly_with_libraries<K: GeometryKernel>(
    model: &AssemblyModel,
    assembly_doc_id: &DocumentId,
    assembly_root: &Path,
    kernel: &K,
    registry: &FeatureRegistry,
    load_child: &mut dyn FnMut(&Path) -> Result<ResolvedChild>,
    libraries: Option<&LibraryResolver>,
) -> Result<AssemblyRegenReport> {
    let mut walk = RegenWalk {
        stack: Vec::new(),
        libraries,
        parts: BTreeMap::new(),
    };
    let mut revisions = BTreeMap::new();
    let mut consistent_loader = |path: &Path| {
        let child = load_child(path)?;
        if model.has_articulations() {
            let ResolvedChild::Versioned { revision, .. } = &child else {
                return Err(OpenCadError::validation(
                    "articulated sources require versioned loader snapshots",
                ));
            };
            if revision.is_empty()
                || revisions
                    .insert(path.to_path_buf(), revision.clone())
                    .is_some_and(|previous| previous != *revision)
            {
                return Err(OpenCadError::validation(
                    "source changed during articulated regeneration",
                ));
            }
        }
        Ok(child)
    };
    regenerate_assembly_with_stack(
        model,
        assembly_doc_id,
        AssemblyPaths {
            root: assembly_root,
            document: assembly_root,
            articulation: None,
        },
        kernel,
        registry,
        &mut consistent_loader,
        &mut walk,
    )
}

/// Recursion state shared by one regeneration: the active document stack
/// (cycle detection) and the optional project library resolver.
struct RegenWalk<'a> {
    stack: Vec<AssemblyStackEntry>,
    libraries: Option<&'a LibraryResolver>,
    /// Parts regenerated so far, before placement (MCAD-P17-058).
    parts: BTreeMap<PartKey, SharedPart>,
}

/// What the shape of a placed part depends on: its document, the revision of
/// that document and the overrides of the instance.
type PartKey = (PathBuf, String, BTreeMap<String, String>);

/// A regenerated part that instances with the same [`PartKey`] share.
#[derive(Debug, Clone)]
struct SharedPart {
    body: KernelBody,
    warnings: Vec<opencad_core::ValidationMessage>,
}

#[derive(Debug, Clone)]
struct AssemblyStackEntry {
    doc_id: DocumentId,
    canonical_path: PathBuf,
}

struct AssemblyPaths<'a> {
    root: &'a Path,
    document: &'a Path,
    articulation: Option<&'a crate::InstanceArticulation>,
}

fn regenerate_assembly_with_stack<K: GeometryKernel>(
    model: &AssemblyModel,
    assembly_doc_id: &DocumentId,
    paths: AssemblyPaths<'_>,
    kernel: &K,
    registry: &FeatureRegistry,
    load_child: &mut dyn FnMut(&Path) -> Result<ResolvedChild>,
    walk: &mut RegenWalk<'_>,
) -> Result<AssemblyRegenReport> {
    if walk.stack.len() >= 64 {
        return Err(OpenCadError::validation(
            "assembly regeneration depth exceeded",
        ));
    }
    if model.has_articulations() {
        crate::articulation::validate_articulations(model)?;
        let count = model
            .patterns
            .iter()
            .try_fold(model.instances.len(), |n, p| n.checked_add(p.count));
        if count.map_or(true, |n| n > 256) {
            return Err(OpenCadError::validation(
                "articulated expanded root instance budget exceeded",
            ));
        }
    }
    if paths.articulation.is_some() && (!model.patterns.is_empty() || model.instances.len() > 256) {
        return Err(OpenCadError::validation(
            "articulated child patterns/link budget unsupported",
        ));
    }
    let expanded = expand_patterns(model)?;
    expanded.validate(assembly_doc_id)?;
    let canonical_root = fs::canonicalize(paths.root).map_err(|err| {
        OpenCadError::not_found(format!(
            "assembly root '{}' is not accessible: {err}",
            paths.root.display()
        ))
    })?;
    let canonical_path = fs::canonicalize(paths.document).map_err(|err| {
        OpenCadError::not_found(format!(
            "assembly document '{}' is not accessible: {err}",
            paths.document.display()
        ))
    })?;
    if let Some(previous) = walk
        .stack
        .iter()
        .find(|entry| entry.doc_id == *assembly_doc_id || entry.canonical_path == canonical_path)
    {
        return Err(OpenCadError::validation(format!(
            "assembly cycle detected at document '{}' (path '{}', already in '{}')",
            assembly_doc_id,
            canonical_path.display(),
            previous.canonical_path.display()
        )));
    }
    validate_duplicate_component_paths(&expanded, &canonical_root, walk.libraries)?;
    walk.stack.push(AssemblyStackEntry {
        doc_id: assembly_doc_id.clone(),
        canonical_path,
    });

    let result = (|| {
        let (mut model, mate_solve) = if expanded.mates.is_empty() {
            (expanded, None)
        } else {
            let (instances, report) = crate::solve::solve_assembly_mates(&expanded)?;
            let mut solved = expanded;
            solved.instances = instances;
            (solved, Some(report))
        };

        let context_dof = if model.has_context_constraints() {
            model = crate::context::solve_parent_context(
                &model,
                assembly_doc_id,
                paths.root,
                load_child,
            )?;
            Some(0)
        } else {
            None
        };

        if let Some(articulation) = paths.articulation {
            model = crate::articulation::posed_child(&model, articulation)?;
        }

        let dof = match &mate_solve {
            Some(solve) => solve.dof,
            None => crate::dof::AssemblyDofModel::build(&model.instances, &model.mates)
                .total_instance_dof() as i32,
        };

        let mut instance_results = Vec::new();
        let mut placed_bodies = Vec::new();
        let mut leaves = Vec::new();

        for instance in &model.instances {
            let Some(component) = model.component(&instance.component) else {
                instance_results.push(InstanceRegenResult {
                    instance_id: instance.id.clone(),
                    status: InstanceRegenStatus::Failed(format!(
                        "unknown component '{}'",
                        instance.component
                    )),
                    body: None,
                });
                continue;
            };

            match regenerate_instance(
                component, instance, paths.root, kernel, registry, load_child, walk,
            ) {
                Ok((body, instance_leaves)) => {
                    leaves.extend(instance_leaves);
                    if leaves.len() > 100000 {
                        return Err(OpenCadError::validation("assembly leaf budget exceeded"));
                    }
                    placed_bodies.push(body.clone());
                    instance_results.push(InstanceRegenResult {
                        instance_id: instance.id.clone(),
                        status: InstanceRegenStatus::Ok,
                        body: Some(body),
                    });
                }
                Err(err) => {
                    instance_results.push(InstanceRegenResult {
                        instance_id: instance.id.clone(),
                        status: InstanceRegenStatus::Failed(err.to_string()),
                        body: None,
                    });
                }
            }
        }

        let successful_instances = instance_results
            .iter()
            .filter(|result| matches!(result.status, InstanceRegenStatus::Ok))
            .count();

        if model.has_articulations() && successful_instances != instance_results.len() {
            let failures: Vec<_> = instance_results
                .iter()
                .filter_map(|i| match &i.status {
                    InstanceRegenStatus::Failed(e) => Some(e.as_str()),
                    _ => None,
                })
                .collect();
            return Err(OpenCadError::validation(format!(
                "articulated scene incomplete: {}",
                failures.join("; ")
            )));
        }
        if model.has_articulations() && leaves.iter().any(|l| l.source_revision.is_empty()) {
            return Err(OpenCadError::validation(
                "articulated leaves require source revisions from loader",
            ));
        }
        if model.has_articulations() {
            let mut revisions = BTreeMap::new();
            for leaf in &leaves {
                if let Some(previous) = revisions.insert(&leaf.source_path, &leaf.source_revision) {
                    if previous != &leaf.source_revision {
                        return Err(OpenCadError::validation(
                            "child source changed during articulated regeneration",
                        ));
                    }
                }
            }
            leaves.sort_by(|a, b| {
                a.instance_path
                    .iter()
                    .map(|id| id.as_str())
                    .cmp(b.instance_path.iter().map(|id| id.as_str()))
            });
        }
        if model.has_articulations()
            && leaves
                .iter()
                .any(|l| !kernel.has_exact_rigid_placement(&l.body))
        {
            return Err(OpenCadError::validation("articulated physical evidence requires exact rigid-placement bodies; synthetic Mock shapes are unsupported"));
        }
        let compound_body = if placed_bodies.is_empty() {
            None
        } else {
            Some(kernel.make_compound(&placed_bodies)?)
        };

        let bounding_box = aggregate_bounding_box(kernel, &placed_bodies)?;
        let mass = aggregate_mass(kernel, &placed_bodies, DEFAULT_DENSITY_KG_PER_M3)?;

        let scene = AssemblyScene {
            leaves,
            articulated: model.has_articulations(),
            context_dof,
            instances: instance_results.clone(),
            compound_body,
            bounding_box,
            mass,
        };

        Ok(AssemblyRegenReport {
            instance_count: instance_results.len(),
            successful_instances,
            instances: instance_results,
            scene,
            dof,
            mate_solve,
        })
    })();
    walk.stack.pop();
    result
}

fn validate_duplicate_component_paths(
    model: &AssemblyModel,
    canonical_root: &Path,
    libraries: Option<&LibraryResolver>,
) -> Result<()> {
    let mut paths = BTreeMap::new();
    for component in &model.components {
        let canonical_path = if component.source_kind == ComponentSourceKind::LibraryPart {
            // Unresolvable library components are reported per instance.
            match libraries.map(|l| l.resolve(component)) {
                Some(Ok(resolved)) => resolved.path,
                _ => continue,
            }
        } else {
            match validate_component_path(canonical_root, component.path_source()?) {
                Ok(path) => path,
                Err(OpenCadError::NotFound(_)) => {
                    // Missing children are reported per instance during regeneration.
                    continue;
                }
                Err(error) => return Err(error),
            }
        };
        if let Some(previous_id) = paths.insert(canonical_path.clone(), component.id.clone()) {
            if previous_id != component.id {
                return Err(OpenCadError::validation(format!(
                    "components '{}' and '{}' resolve to the same child document '{}'",
                    previous_id,
                    component.id,
                    canonical_path.display()
                )));
            }
        }
    }
    Ok(())
}

fn regenerate_instance<K: GeometryKernel>(
    component: &Component,
    instance: &crate::Instance,
    assembly_root: &Path,
    kernel: &K,
    registry: &FeatureRegistry,
    load_child: &mut dyn FnMut(&Path) -> Result<ResolvedChild>,
    walk: &mut RegenWalk<'_>,
) -> Result<(KernelBody, Vec<ScopedLeaf>)> {
    let transform = instance.placement.transform;
    let (child_path, library) = if component.source_kind == ComponentSourceKind::LibraryPart {
        let resolver = walk.libraries.ok_or_else(|| {
            OpenCadError::validation(format!(
                "component '{}' is a library part, but no project library table was provided",
                component.id
            ))
        })?;
        let resolved = resolver.resolve(component)?;
        (resolved.path.clone(), Some(resolved))
    } else {
        if !instance.parameter_overrides.is_empty() {
            return Err(OpenCadError::validation(format!(
                "instance '{}' overrides parameters, but only instances of library part \
                 components can",
                instance.id
            )));
        }
        (
            validate_component_path(assembly_root, component.path_source()?)?,
            None,
        )
    };

    let child_root = assembly_root_for_path(&child_path);
    let (loaded, revision) = match load_child(&child_path)? {
        ResolvedChild::Versioned { revision, child } => (*child, revision),
        child => (child, String::new()),
    };
    if let Some(pose) = &instance.articulation {
        if pose.source_revision != revision {
            return Err(OpenCadError::validation(
                "child articulation source revision is stale",
            ));
        }
    }
    let mut leaves = Vec::new();
    let body = match loaded {
        ResolvedChild::Part(mut child) => {
            if child.doc_id != component.source_doc {
                return Err(OpenCadError::validation(format!(
                    "component '{}' expects document '{}' but loaded part '{}'",
                    component.id, component.source_doc, child.doc_id
                )));
            }
            if !matches!(
                component.source_kind,
                ComponentSourceKind::Part | ComponentSourceKind::LibraryPart
            ) {
                return Err(OpenCadError::validation(format!(
                    "component '{}' expects assembly but '{}' is a part document",
                    component.id,
                    child_path.display()
                )));
            }
            let key = (
                child_path.clone(),
                revision.clone(),
                instance.parameter_overrides.clone(),
            );
            // Without a revision, two loads need not have given the same part.
            let shared = walk.parts.get(&key).filter(|_| !revision.is_empty());
            let SharedPart { body, warnings } = match shared {
                Some(part) => part.clone(),
                None => {
                    if let Some(entry) = &library {
                        entry.apply_parameter_overrides(
                            &instance.parameter_overrides,
                            &mut child.parameters,
                        )?;
                    }
                    child
                        .part
                        .regenerate(
                            kernel,
                            registry,
                            Some(&child.parameters),
                            Some(&child.semantic_refs),
                        )
                        .map_err(|err| {
                            let overrides = if instance.parameter_overrides.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    " with overrides {}",
                                    instance
                                        .parameter_overrides
                                        .iter()
                                        .map(|(name, value)| format!("{name}={value}"))
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                )
                            };
                            OpenCadError::Other(format!(
                                "child part '{}' regen failed{overrides}: {err}",
                                component.id
                            ))
                        })?;

                    let body = child
                        .part
                        .active_body()
                        .ok_or_else(|| {
                            OpenCadError::validation("child part has no active solid body")
                        })?
                        .clone();
                    // The part itself is fine, so a check that fails says nothing.
                    let warnings = child
                        .part
                        .idle_cut_warnings(kernel, &child.semantic_refs)
                        .unwrap_or_default();
                    let part = SharedPart { body, warnings };
                    walk.parts.insert(key, part.clone());
                    part
                }
            };
            leaves.push(ScopedLeaf {
                instance_path: vec![instance.id.clone()],
                source_doc: child.doc_id,
                source_revision: revision.clone(),
                source_path: child_path.clone(),
                component: component.id.clone(),
                placement: RigidTransform::identity(),
                body: body.clone(),
                library: library.as_ref().map(|entry| LibraryLeafSource {
                    reference: entry.reference.clone(),
                    revision: entry.revision.clone(),
                    parameter_overrides: instance.parameter_overrides.clone(),
                }),
                warnings,
            });
            body
        }
        ResolvedChild::Assembly { model, doc_id } => {
            if doc_id != component.source_doc {
                return Err(OpenCadError::validation(format!(
                    "component '{}' expects document '{}' but loaded assembly '{}'",
                    component.id, component.source_doc, doc_id
                )));
            }
            if component.source_kind == ComponentSourceKind::LibraryPart {
                return Err(OpenCadError::validation(format!(
                    "library component '{}' resolves to the assembly document '{}'; \
                     library entries must be part documents",
                    component.id,
                    child_path.display()
                )));
            }
            if component.source_kind == ComponentSourceKind::Part {
                return Err(OpenCadError::validation(format!(
                    "component '{}' expects part but '{}' is an assembly document",
                    component.id,
                    child_path.display()
                )));
            }
            if model.has_articulations() {
                return Err(OpenCadError::validation(
                    "nested articulated scopes are unsupported",
                ));
            }
            let report = regenerate_assembly_with_stack(
                &model,
                &doc_id,
                AssemblyPaths {
                    root: &child_root,
                    document: &child_path,
                    articulation: instance.articulation.as_ref(),
                },
                kernel,
                registry,
                load_child,
                walk,
            )?;
            if report.successful_instances != report.instance_count {
                let failures: Vec<_> = report
                    .instances
                    .iter()
                    .filter_map(|i| match &i.status {
                        InstanceRegenStatus::Failed(message) => Some(message.as_str()),
                        InstanceRegenStatus::Ok => None,
                    })
                    .collect();
                return Err(OpenCadError::validation(format!(
                    "child assembly has failed geometry: {}",
                    failures.join("; ")
                )));
            }
            leaves = report.scene.leaves;
            for leaf in &mut leaves {
                leaf.instance_path.insert(0, instance.id.clone());
            }
            report.scene.compound_body.ok_or_else(|| {
                let detail = report
                    .instances
                    .iter()
                    .find_map(|instance| match &instance.status {
                        InstanceRegenStatus::Failed(message) => Some(message.as_str()),
                        InstanceRegenStatus::Ok => None,
                    })
                    .unwrap_or("no geometry");
                OpenCadError::validation(format!(
                    "child assembly '{}' failed: {detail}",
                    component.id
                ))
            })?
        }
        ResolvedChild::Versioned { .. } => {
            return Err(OpenCadError::validation(
                "nested loader revision wrapper is invalid",
            ))
        }
    };
    for leaf in &mut leaves {
        leaf.placement = transform.compose(leaf.placement);
        leaf.body = kernel.transform_body(leaf.body.clone(), transform)?;
    }
    Ok((kernel.transform_body(body, transform)?, leaves))
}

fn assembly_root_for_path(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| path.to_path_buf())
    }
}

fn aggregate_bounding_box<K: GeometryKernel>(
    kernel: &K,
    bodies: &[KernelBody],
) -> Result<Option<BoundingBox>> {
    let mut merged: Option<BoundingBox> = None;
    for body in bodies {
        let bbox = kernel.bounding_box(body)?;
        merged = Some(match merged {
            None => bbox,
            Some(current) => merge_bounding_boxes(current, bbox),
        });
    }
    Ok(merged)
}

fn aggregate_mass<K: GeometryKernel>(
    kernel: &K,
    bodies: &[KernelBody],
    density_kg_per_m3: f64,
) -> Result<Option<MassProperties>> {
    let mut total_volume = 0.0;
    let mut total_area = 0.0;
    let mut total_mass = 0.0;
    let mut weighted_com = [0.0_f64; 3];

    for body in bodies {
        let props = kernel.mass_properties(body, density_kg_per_m3)?;
        total_volume += props.volume_m3;
        total_area += props.area_m2;
        total_mass += props.mass_kg;
        for (axis, weight) in weighted_com.iter_mut().enumerate() {
            *weight += props.center_of_mass[axis] * props.mass_kg;
        }
    }

    if bodies.is_empty() {
        return Ok(None);
    }

    let center_of_mass = if total_mass > 0.0 {
        [
            weighted_com[0] / total_mass,
            weighted_com[1] / total_mass,
            weighted_com[2] / total_mass,
        ]
    } else {
        [0.0, 0.0, 0.0]
    };

    Ok(Some(MassProperties {
        volume_m3: total_volume,
        area_m2: total_area,
        mass_kg: total_mass,
        center_of_mass,
    }))
}

fn merge_bounding_boxes(a: BoundingBox, b: BoundingBox) -> BoundingBox {
    BoundingBox {
        min: [
            a.min[0].min(b.min[0]),
            a.min[1].min(b.min[1]),
            a.min[2].min(b.min[2]),
        ],
        max: [
            a.max[0].max(b.max[0]),
            a.max[1].max(b.max[1]),
            a.max[2].max(b.max[2]),
        ],
    }
}

pub fn tessellate_assembly_scene<K: GeometryKernel>(
    kernel: &K,
    scene: &AssemblyScene,
    settings: &TessellationSettings,
) -> Result<MeshSet> {
    Ok(MeshSet::merge(
        &tessellate_assembly_instances(kernel, scene, settings)?
            .into_iter()
            .map(|instance| instance.mesh_set)
            .collect::<Vec<_>>(),
    ))
}

/// Per-instance tessellation for multi-color viewport rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct InstanceMesh {
    pub instance_id: InstanceId,
    pub mesh_set: MeshSet,
}

pub fn tessellate_assembly_instances<K: GeometryKernel>(
    kernel: &K,
    scene: &AssemblyScene,
    settings: &TessellationSettings,
) -> Result<Vec<InstanceMesh>> {
    let mut meshes = Vec::new();
    for instance in &scene.instances {
        let Some(body) = instance.body.as_ref() else {
            continue;
        };
        meshes.push(InstanceMesh {
            instance_id: instance.instance_id.clone(),
            mesh_set: kernel.tessellate(body, settings)?,
        });
    }

    if meshes.is_empty() {
        return Err(OpenCadError::validation(
            "assembly scene has no tessellatable bodies",
        ));
    }

    Ok(meshes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instance::{Instance, Placement};
    use opencad_core::{ComponentId, DocumentId, InstanceId};
    use opencad_feature::bracket_base_plate;
    use opencad_geometry::MockGeometryKernel;
    use std::cell::Cell;
    use tempfile::tempdir;

    fn child_part() -> ChildPart {
        ChildPart {
            doc_id: DocumentId::new("doc:bracket_001").expect("id"),
            parameters: opencad_graph::bracket_parameters(),
            part: bracket_base_plate().expect("model"),
            semantic_refs: Vec::new(),
        }
    }

    fn assembly_component(
        id: &str,
        source_path: &str,
        source_doc: &str,
        source_kind: ComponentSourceKind,
    ) -> Result<Component> {
        let mut component = Component::new(
            ComponentId::new(id)?,
            source_path,
            DocumentId::new(source_doc)?,
        );
        component.source_kind = source_kind;
        Ok(component)
    }

    fn one_instance(component: &str, id: &str) -> Result<Instance> {
        Ok(Instance::new(
            InstanceId::new(id)?,
            ComponentId::new(component)?,
            Placement::identity(),
            id,
        ))
    }

    fn empty_assembly(component: Component, instance: Instance) -> AssemblyModel {
        AssemblyModel {
            components: vec![component],
            instances: vec![instance],
            mates: Vec::new(),
            connectors: Vec::new(),
            patterns: Vec::new(),
            joints: Vec::new(),
            exploded_views: Vec::new(),
            couplings: Vec::new(),
        }
    }

    fn touch(path: &Path) {
        std::fs::write(path, b"fixture").expect("touch fixture");
    }

    #[test]
    fn regenerates_two_instances() -> Result<()> {
        let model = AssemblyModel {
            components: vec![Component::new(
                ComponentId::new("component:bracket")?,
                "parts/bracket.ocad.d",
                DocumentId::new("doc:bracket_001")?,
            )],
            instances: vec![
                Instance::new(
                    InstanceId::new("instance:left")?,
                    ComponentId::new("component:bracket")?,
                    Placement::identity(),
                    "Left",
                ),
                Instance::new(
                    InstanceId::new("instance:right")?,
                    ComponentId::new("component:bracket")?,
                    Placement::new(RigidTransform::from_translation([0.2, 0.0, 0.0])),
                    "Right",
                ),
            ],
            mates: Vec::new(),
            connectors: Vec::new(),
            patterns: Vec::new(),
            joints: Vec::new(),
            exploded_views: Vec::new(),
            couplings: Vec::new(),
        };

        let dir = tempdir().expect("tempdir");
        let child_path = dir.path().join("parts/bracket.ocad.d");
        std::fs::create_dir_all(&child_path).expect("mkdir");

        let kernel = MockGeometryKernel::new();
        let registry = FeatureRegistry::with_defaults();
        let assembly_id = DocumentId::new("doc:assembly_001")?;

        let mut loader = |_path: &Path| Ok(ResolvedChild::Part(Box::new(child_part())));
        let report = regenerate_assembly(
            &model,
            &assembly_id,
            dir.path(),
            &kernel,
            &registry,
            &mut loader,
        )?;

        assert_eq!(report.instance_count, 2);
        assert_eq!(report.successful_instances, 2);
        assert!(report.scene.compound_body.is_some());
        assert!(report.scene.mass.is_some());
        Ok(())
    }

    /// MCAD-P17-058: instances share a part only if document, revision and
    /// overrides are the same.
    #[test]
    fn repeated_parts_regenerate_once() -> Result<()> {
        let component = assembly_component(
            "component:bracket",
            "bracket.ocad.d",
            "doc:bracket_001",
            ComponentSourceKind::Part,
        )?;
        let mut model = empty_assembly(component, one_instance("component:bracket", "instance:0")?);
        for index in 1..4 {
            let id = format!("instance:{index}");
            let mut instance = one_instance("component:bracket", &id)?;
            instance.placement =
                Placement::new(RigidTransform::from_translation([index as f64, 0., 0.]));
            model.instances.push(instance);
        }
        let dir = tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("bracket.ocad.d")).expect("mkdir");

        // Kernel calls and volume of the whole assembly.
        let run = |revision: &dyn Fn(usize) -> String| -> Result<(u64, f64)> {
            let mock = MockGeometryKernel::new();
            let kernel = opencad_geometry::CountingGeometryKernel::new(&mock);
            let mut loads = 0;
            let mut loader = |_path: &Path| {
                loads += 1;
                Ok(ResolvedChild::Part(Box::new(child_part())).with_revision(revision(loads)))
            };
            let report = regenerate_assembly(
                &model,
                &DocumentId::new("doc:assembly_001")?,
                dir.path(),
                &kernel,
                &FeatureRegistry::with_defaults(),
                &mut loader,
            )?;
            assert_eq!(report.successful_instances, 4);
            let bodies: std::collections::BTreeSet<_> =
                report.scene.leaves.iter().map(|leaf| leaf.body.0).collect();
            assert_eq!(bodies.len(), 4, "each instance places its own body");
            let volume = report.scene.mass.expect("mass").volume_m3;
            Ok((kernel.call_count(), volume))
        };
        let shared = run(&|_| "a".into())?;
        let changed = run(&|load| format!("r{load}"))?;
        let one_changed = run(&|load| if load == 4 { "b".into() } else { "a".into() })?;
        let unknown = run(&|_| String::new())?;
        // Three regenerations are saved, or two with one other revision.
        assert_eq!(changed.0, unknown.0);
        assert!(shared.0 < changed.0);
        assert_eq!((changed.0 - shared.0) * 2, (changed.0 - one_changed.0) * 3);
        for other in [changed, one_changed, unknown] {
            assert!((shared.1 - other.1).abs() <= 1e-15);
        }
        Ok(())
    }

    #[test]
    fn missing_child_reports_instance_error() -> Result<()> {
        let model = AssemblyModel {
            components: vec![Component::new(
                ComponentId::new("component:bracket")?,
                "missing.ocad.d",
                DocumentId::new("doc:bracket_001")?,
            )],
            instances: vec![Instance::new(
                InstanceId::new("instance:only")?,
                ComponentId::new("component:bracket")?,
                Placement::identity(),
                "Only",
            )],
            mates: Vec::new(),
            connectors: Vec::new(),
            patterns: Vec::new(),
            joints: Vec::new(),
            exploded_views: Vec::new(),
            couplings: Vec::new(),
        };

        let dir = tempdir().expect("tempdir");
        let kernel = MockGeometryKernel::new();
        let registry = FeatureRegistry::with_defaults();
        let assembly_id = DocumentId::new("doc:assembly_001")?;

        let mut loader = |_path: &Path| Ok(ResolvedChild::Part(Box::new(child_part())));
        let report = regenerate_assembly(
            &model,
            &assembly_id,
            dir.path(),
            &kernel,
            &registry,
            &mut loader,
        )?;

        assert_eq!(report.successful_instances, 0);
        assert!(matches!(
            report.instances[0].status,
            InstanceRegenStatus::Failed(_)
        ));
        Ok(())
    }

    #[test]
    fn indirect_nested_cycle_is_localized_and_reports_cycle() -> Result<()> {
        let root = tempdir().expect("tempdir");
        let a_path = root.path().join("a.ocad");
        let b_path = root.path().join("b.ocad");
        touch(&a_path);
        touch(&b_path);

        let a_id = DocumentId::new("doc:a")?;
        let b_id = DocumentId::new("doc:b")?;
        let model_a = empty_assembly(
            assembly_component(
                "component:b",
                "b.ocad",
                "doc:b",
                ComponentSourceKind::Assembly,
            )?,
            one_instance("component:b", "instance:b")?,
        );
        let model_b = empty_assembly(
            assembly_component(
                "component:a",
                "a.ocad",
                "doc:a",
                ComponentSourceKind::Assembly,
            )?,
            one_instance("component:a", "instance:a")?,
        );
        let kernel = MockGeometryKernel::new();
        let registry = FeatureRegistry::with_defaults();
        let mut loader = |path: &Path| {
            if path.file_name().and_then(|name| name.to_str()) == Some("b.ocad") {
                Ok(ResolvedChild::Assembly {
                    model: Box::new(model_b.clone()),
                    doc_id: b_id.clone(),
                })
            } else {
                Ok(ResolvedChild::Assembly {
                    model: Box::new(model_a.clone()),
                    doc_id: a_id.clone(),
                })
            }
        };

        let report = regenerate_assembly(
            &model_a,
            &a_id,
            root.path(),
            &kernel,
            &registry,
            &mut loader,
        )?;
        assert_eq!(report.successful_instances, 0);
        assert!(matches!(
            &report.instances[0].status,
            InstanceRegenStatus::Failed(message) if message.contains("cycle")
        ));
        Ok(())
    }

    #[test]
    fn sibling_nested_assembly_reuse_is_allowed() -> Result<()> {
        let root = tempdir().expect("tempdir");
        let nested_path = root.path().join("nested.ocad");
        let part_path = root.path().join("part.ocad");
        touch(&nested_path);
        touch(&part_path);
        let nested_id = DocumentId::new("doc:nested")?;
        let part_id = DocumentId::new("doc:bracket_001")?;
        let nested_model = empty_assembly(
            assembly_component(
                "component:part",
                "part.ocad",
                "doc:bracket_001",
                ComponentSourceKind::Part,
            )?,
            one_instance("component:part", "instance:part")?,
        );
        let parent = AssemblyModel {
            components: vec![assembly_component(
                "component:nested",
                "nested.ocad",
                "doc:nested",
                ComponentSourceKind::Assembly,
            )?],
            instances: vec![
                one_instance("component:nested", "instance:first")?,
                one_instance("component:nested", "instance:second")?,
            ],
            mates: Vec::new(),
            connectors: Vec::new(),
            patterns: Vec::new(),
            joints: Vec::new(),
            exploded_views: Vec::new(),
            couplings: Vec::new(),
        };
        let kernel = MockGeometryKernel::new();
        let registry = FeatureRegistry::with_defaults();
        let mut loader = |path: &Path| {
            if path.file_name().and_then(|name| name.to_str()) == Some("nested.ocad") {
                Ok(ResolvedChild::Assembly {
                    model: Box::new(nested_model.clone()),
                    doc_id: nested_id.clone(),
                })
            } else {
                Ok(ResolvedChild::Part(Box::new(ChildPart {
                    doc_id: part_id.clone(),
                    ..child_part()
                })))
            }
        };
        let report = regenerate_assembly(
            &parent,
            &DocumentId::new("doc:parent")?,
            root.path(),
            &kernel,
            &registry,
            &mut loader,
        )?;
        assert_eq!(report.successful_instances, 2);
        Ok(())
    }

    #[test]
    fn source_document_mismatch_is_reported_for_part_and_assembly() -> Result<()> {
        let root = tempdir().expect("tempdir");
        let part_path = root.path().join("part.ocad");
        let assembly_path = root.path().join("nested.ocad");
        touch(&part_path);
        touch(&assembly_path);
        let part_component = Component::new(
            ComponentId::new("component:part")?,
            "part.ocad",
            DocumentId::new("doc:expected_part")?,
        );
        let assembly_component = assembly_component(
            "component:assembly",
            "nested.ocad",
            "doc:expected_assembly",
            ComponentSourceKind::Assembly,
        )?;
        let model = AssemblyModel {
            components: vec![part_component, assembly_component],
            instances: vec![
                one_instance("component:part", "instance:part")?,
                one_instance("component:assembly", "instance:assembly")?,
            ],
            mates: Vec::new(),
            connectors: Vec::new(),
            patterns: Vec::new(),
            joints: Vec::new(),
            exploded_views: Vec::new(),
            couplings: Vec::new(),
        };
        let kernel = MockGeometryKernel::new();
        let registry = FeatureRegistry::with_defaults();
        let actual_part_id = DocumentId::new("doc:actual_part")?;
        let actual_assembly_id = DocumentId::new("doc:actual_assembly")?;
        let mut loader = |path: &Path| {
            if path.file_name().and_then(|name| name.to_str()) == Some("part.ocad") {
                Ok(ResolvedChild::Part(Box::new(ChildPart {
                    doc_id: actual_part_id.clone(),
                    ..child_part()
                })))
            } else {
                Ok(ResolvedChild::Assembly {
                    model: Box::new(AssemblyModel::default()),
                    doc_id: actual_assembly_id.clone(),
                })
            }
        };
        let report = regenerate_assembly(
            &model,
            &DocumentId::new("doc:parent")?,
            root.path(),
            &kernel,
            &registry,
            &mut loader,
        )?;
        assert_eq!(report.successful_instances, 0);
        assert!(report.instances.iter().all(|instance| {
            matches!(&instance.status, InstanceRegenStatus::Failed(message) if message.contains("expects document"))
        }));
        Ok(())
    }

    #[test]
    fn failed_child_can_be_retried_without_mutating_the_model() -> Result<()> {
        let root = tempdir().expect("tempdir");
        let child_path = root.path().join("part.ocad");
        touch(&child_path);
        let model = empty_assembly(
            Component::new(
                ComponentId::new("component:part")?,
                "part.ocad",
                DocumentId::new("doc:bracket_001")?,
            ),
            one_instance("component:part", "instance:part")?,
        );
        let original = model.clone();
        let kernel = MockGeometryKernel::new();
        let registry = FeatureRegistry::with_defaults();
        let attempts = Cell::new(0);
        let mut loader = |_path: &Path| {
            let attempt = attempts.get();
            attempts.set(attempt + 1);
            if attempt == 0 {
                Err(OpenCadError::validation("transient child failure"))
            } else {
                Ok(ResolvedChild::Part(Box::new(child_part())))
            }
        };
        let first = regenerate_assembly(
            &model,
            &DocumentId::new("doc:parent")?,
            root.path(),
            &kernel,
            &registry,
            &mut loader,
        )?;
        assert_eq!(first.successful_instances, 0);
        let second = regenerate_assembly(
            &model,
            &DocumentId::new("doc:parent")?,
            root.path(),
            &kernel,
            &registry,
            &mut loader,
        )?;
        assert_eq!(second.successful_instances, 1);
        assert_eq!(model, original);
        Ok(())
    }

    #[test]
    fn duplicate_canonical_component_paths_are_rejected() -> Result<()> {
        let root = tempdir().expect("tempdir");
        let parts = root.path().join("parts");
        std::fs::create_dir_all(&parts).expect("parts directory");
        touch(&parts.join("shared.ocad"));
        let model = AssemblyModel {
            components: vec![
                Component::new(
                    ComponentId::new("component:first")?,
                    "parts/shared.ocad",
                    DocumentId::new("doc:first")?,
                ),
                Component::new(
                    ComponentId::new("component:second")?,
                    "parts/./shared.ocad",
                    DocumentId::new("doc:second")?,
                ),
            ],
            instances: Vec::new(),
            mates: Vec::new(),
            connectors: Vec::new(),
            patterns: Vec::new(),
            joints: Vec::new(),
            exploded_views: Vec::new(),
            couplings: Vec::new(),
        };
        let kernel = MockGeometryKernel::new();
        let registry = FeatureRegistry::with_defaults();
        let mut loader = |_path: &Path| Ok(ResolvedChild::Part(Box::new(child_part())));
        let error = regenerate_assembly(
            &model,
            &DocumentId::new("doc:parent")?,
            root.path(),
            &kernel,
            &registry,
            &mut loader,
        )
        .expect_err("duplicate canonical path");
        assert!(error.to_string().contains("same child document"));
        Ok(())
    }

    #[test]
    fn symlink_escape_is_rejected_when_supported() -> Result<()> {
        let root = tempdir().expect("tempdir");
        let outside = tempdir().expect("outside tempdir");
        let outside_file = outside.path().join("outside.ocad");
        let link = root.path().join("link.ocad");
        touch(&outside_file);
        #[cfg(unix)]
        let link_result = std::os::unix::fs::symlink(&outside_file, &link);
        #[cfg(windows)]
        let link_result = std::os::windows::fs::symlink_file(&outside_file, &link);
        if link_result.is_err() {
            return Ok(());
        }
        let error = validate_component_path(root.path(), "link.ocad").expect_err("symlink escape");
        assert!(error.to_string().contains("outside assembly root"));
        Ok(())
    }

    #[test]
    fn detects_common_solid_volume_above_tolerance() -> Result<()> {
        let scene = AssemblyScene {
            leaves: Vec::new(),
            articulated: false,
            context_dof: None,

            instances: vec![
                InstanceRegenResult {
                    instance_id: InstanceId::new("instance:first")?,
                    status: InstanceRegenStatus::Ok,
                    body: Some(KernelBody::new(3)),
                },
                InstanceRegenResult {
                    instance_id: InstanceId::new("instance:second")?,
                    status: InstanceRegenStatus::Ok,
                    body: Some(KernelBody::new(7)),
                },
            ],
            compound_body: None,
            bounding_box: None,
            mass: None,
        };
        let hits = detect_interferences(&MockGeometryKernel::new(), &scene, 1e-12)?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].first.as_str(), "instance:first");
        assert!(hits[0].common_volume_m3 > 0.0);
        Ok(())
    }

    #[test]
    fn interference_policy_requires_positive_explicit_units() {
        assert!(AssemblyInterferenceTolerance::default().validate().is_ok());
        assert!(AssemblyInterferenceTolerance {
            bounds_tolerance_m: 0.0,
            ..AssemblyInterferenceTolerance::default()
        }
        .validate()
        .is_err());
        assert!(AssemblyInterferenceTolerance {
            volume_tolerance_m3: f64::NAN,
            ..AssemblyInterferenceTolerance::default()
        }
        .validate()
        .is_err());
    }

    #[test]
    fn interference_pairs_are_ordered_and_threshold_is_exclusive() -> Result<()> {
        let scene = AssemblyScene {
            leaves: Vec::new(),
            articulated: false,
            context_dof: None,

            instances: vec![
                InstanceRegenResult {
                    instance_id: InstanceId::new("instance:z")?,
                    status: InstanceRegenStatus::Ok,
                    body: Some(KernelBody::new(7)),
                },
                InstanceRegenResult {
                    instance_id: InstanceId::new("instance:a")?,
                    status: InstanceRegenStatus::Ok,
                    body: Some(KernelBody::new(3)),
                },
                InstanceRegenResult {
                    instance_id: InstanceId::new("instance:m")?,
                    status: InstanceRegenStatus::Ok,
                    body: Some(KernelBody::new(5)),
                },
            ],
            compound_body: None,
            bounding_box: None,
            mass: None,
        };
        let kernel = MockGeometryKernel::new();
        let counting = opencad_geometry::CountingGeometryKernel::new(&kernel);
        let hits = detect_interferences_with_tolerance(
            &counting,
            &scene,
            AssemblyInterferenceTolerance::default(),
        )?;
        // MCAD-P17-059: bounds of three bodies, then three pairs.
        assert_eq!(counting.call_count(), 6);
        let pairs = hits
            .iter()
            .map(|hit| (hit.first.as_str(), hit.second.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            pairs,
            vec![
                ("instance:a", "instance:m"),
                ("instance:a", "instance:z"),
                ("instance:m", "instance:z")
            ]
        );

        let exact_common_volume_m3 = (3.0_f64 * 0.001).powi(3);
        let at_threshold = detect_interferences_with_tolerance(
            &kernel,
            &AssemblyScene {
                leaves: Vec::new(),
                articulated: false,
                context_dof: None,

                instances: scene.instances[0..2].to_vec(),
                compound_body: None,
                bounding_box: None,
                mass: None,
            },
            AssemblyInterferenceTolerance {
                volume_tolerance_m3: exact_common_volume_m3,
                ..AssemblyInterferenceTolerance::default()
            },
        )?;
        assert!(at_threshold.is_empty());
        Ok(())
    }
}

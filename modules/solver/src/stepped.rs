//! Reach a distant solution through intermediate ones (ADR-135).

use crate::numeric::{gauss_newton_solve_generic, SolverOptions};
use crate::residual::{evaluate_residuals_generic, ResidualEquation};
use crate::variables::{VarId, VarSet};

/// Largest share of the whole change made in one step.
pub const MAX_STEP: f64 = 0.25;
/// Smallest share of the whole change tried before giving up.
pub const MIN_STEP: f64 = 1.0 / 1024.0;
/// Upper bound for the number of intermediate solves.
pub const MAX_STEP_SOLVES: usize = 100;
/// Gauss-Newton iterations allowed for one intermediate solve.  One that needs
/// more has left the path and may arrive at a mirrored solution (ADR-136).
pub const STEP_ITERATIONS: usize = 8;

/// Damping of the intermediate solves.  They start near their solution, where
/// the default damping only slows down shapes that are almost flat.
pub const STEP_DAMPING: f64 = 1e-8;

/// An equation whose residual is wanted to be `target` instead of zero.
#[derive(Debug)]
struct Towards<'a, E> {
    equation: &'a E,
    target: f64,
}

impl<E: ResidualEquation> ResidualEquation for Towards<'_, E> {
    fn involved_vars(&self) -> Vec<VarId> {
        self.equation.involved_vars()
    }

    fn residual(&self, vars: &VarSet) -> f64 {
        self.equation.residual(vars) - self.target
    }
}

/// Follow the solution while the residuals of `vars` shrink evenly to zero.
///
/// For a dimension this means passing through its intermediate values.
/// Returns variables that satisfy the original `equations` within
/// `options.tolerance`, or `None` if no continuous path was found.
pub fn solve_in_steps<E: ResidualEquation>(
    equations: &[E],
    mut vars: VarSet,
    options: &SolverOptions,
) -> Option<VarSet> {
    let start = evaluate_residuals_generic(equations, &vars);
    if start.iter().any(|residual| !residual.is_finite()) {
        return None;
    }
    let options = SolverOptions {
        damping: options.damping.min(STEP_DAMPING),
        max_iterations: options.max_iterations.min(STEP_ITERATIONS),
        ..options.clone()
    };
    let (mut done, mut step) = (0.0_f64, MAX_STEP);
    for _ in 0..MAX_STEP_SOLVES {
        let next = (done + step).min(1.0);
        let towards: Vec<_> = equations
            .iter()
            .zip(&start)
            .map(|(equation, residual)| Towards {
                equation,
                target: residual * (1.0 - next),
            })
            .collect();
        let output = gauss_newton_solve_generic(&towards, vars.clone(), &options);
        if output.converged {
            (vars, done) = (output.vars, next);
            if done >= 1.0 {
                return Some(vars);
            }
            step = (step * 2.0).min(MAX_STEP);
        } else {
            // Few tries, so that contradictory sizes are reported soon.
            if step <= MIN_STEP {
                return None;
            }
            step = (step / 8.0).max(MIN_STEP);
        }
    }
    None
}

//! Two-proportion z-test for A/B experiment significance — no external stats crate needed.

#[derive(Debug, Clone, serde::Serialize)]
pub struct VariantResult {
    pub variant: String,
    pub exposed: u64,
    pub converted: u64,
    pub conversion_rate: f64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ExperimentResult {
    pub variants: Vec<VariantResult>,
    /// p-value of a two-proportion z-test between the first (control) and each other variant.
    pub p_values: Vec<f64>,
    pub significant: Vec<bool>,
}

pub fn analyze(variants: &[(String, u64, u64)]) -> ExperimentResult {
    let results: Vec<VariantResult> = variants
        .iter()
        .map(|(name, exposed, converted)| VariantResult {
            variant: name.clone(),
            exposed: *exposed,
            converted: *converted,
            conversion_rate: if *exposed > 0 { *converted as f64 / *exposed as f64 } else { 0.0 },
        })
        .collect();

    let mut p_values = Vec::new();
    let mut significant = Vec::new();
    if let Some(control) = results.first() {
        for v in results.iter().skip(1) {
            let p = two_proportion_z_test(control.converted, control.exposed, v.converted, v.exposed);
            significant.push(p < 0.05);
            p_values.push(p);
        }
    }

    ExperimentResult { variants: results, p_values, significant }
}

/// Two-tailed p-value approximation via the standard normal CDF (Abramowitz-Stegun).
fn two_proportion_z_test(c1: u64, n1: u64, c2: u64, n2: u64) -> f64 {
    if n1 == 0 || n2 == 0 {
        return 1.0;
    }
    let p1 = c1 as f64 / n1 as f64;
    let p2 = c2 as f64 / n2 as f64;
    let pooled = (c1 + c2) as f64 / (n1 + n2) as f64;
    let se = (pooled * (1.0 - pooled) * (1.0 / n1 as f64 + 1.0 / n2 as f64)).sqrt();
    if se == 0.0 {
        return 1.0;
    }
    let z = (p1 - p2).abs() / se;
    2.0 * (1.0 - standard_normal_cdf(z))
}

fn standard_normal_cdf(z: f64) -> f64 {
    0.5 * (1.0 + erf(z / std::f64::consts::SQRT_2))
}

/// Abramowitz-Stegun erf approximation, max error ~1.5e-7.
fn erf(x: f64) -> f64 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let x = x.abs();
    let a1 = 0.254829592;
    let a2 = -0.284496736;
    let a3 = 1.421413741;
    let a4 = -1.453152027;
    let a5 = 1.061405429;
    let p = 0.3275911;
    let t = 1.0 / (1.0 + p * x);
    let y = 1.0 - (((((a5 * t + a4) * t) + a3) * t + a2) * t + a1) * t * (-x * x).exp();
    sign * y
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_variants_not_significant() {
        let r = analyze(&[("control".into(), 1000, 100), ("treatment".into(), 1000, 102)]);
        assert!(!r.significant[0]);
    }

    #[test]
    fn large_gap_is_significant() {
        let r = analyze(&[("control".into(), 1000, 100), ("treatment".into(), 1000, 300)]);
        assert!(r.significant[0]);
    }
}

//! Invariant for the synthetic payment demo, independent of HTTP transport.
use serde::Deserialize;
use std::collections::HashSet;

const EXPECTED_AMOUNT_CENTS: u64 = 10_000;

#[derive(Debug, Deserialize)]
pub struct Charge {
    pub id: String,
    pub amount_cents: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail,
}

pub fn verify_charges(retry: &Charge, charges: &[Charge]) -> Result<Verdict, &'static str> {
    if retry.id.trim().is_empty() || retry.amount_cents != EXPECTED_AMOUNT_CENTS {
        return Err("the payment retry did not report a valid $100.00 charge");
    }

    let mut ids = HashSet::new();
    for charge in charges {
        if charge.id.trim().is_empty() || charge.amount_cents != EXPECTED_AMOUNT_CENTS {
            return Err("the provider reported an invalid charge record");
        }
        if !ids.insert(charge.id.as_str()) {
            return Err("the provider repeated a charge ID");
        }
    }

    if !ids.contains(retry.id.as_str()) {
        return Err("the provider records do not contain the charge reported by the retry");
    }

    if charges.len() == 1 {
        Ok(Verdict::Pass)
    } else {
        Ok(Verdict::Fail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn charge(id: &str) -> Charge {
        Charge {
            id: id.into(),
            amount_cents: 10_000,
        }
    }

    #[test]
    fn one_matching_charge_passes() {
        assert_eq!(
            verify_charges(&charge("a"), &[charge("a")]),
            Ok(Verdict::Pass)
        );
    }

    #[test]
    fn distinct_charges_for_the_order_fail() {
        assert_eq!(
            verify_charges(&charge("b"), &[charge("a"), charge("b")]),
            Ok(Verdict::Fail)
        );
    }

    #[test]
    fn incomplete_or_invalid_evidence_returns_an_error() {
        assert!(verify_charges(&charge("a"), &[]).is_err());
        assert!(verify_charges(&charge("a"), &[charge("b")]).is_err());
        assert!(verify_charges(&charge("a"), &[charge("a"), charge("a")]).is_err());
        let wrong_amount = Charge {
            id: "a".into(),
            amount_cents: 100,
        };
        assert!(verify_charges(&charge("a"), &[wrong_amount]).is_err());
    }
}

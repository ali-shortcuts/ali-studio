//! Fixture project for the wave-10 agent end-to-end proof.
//! Pristine copy: the harness copies this tree to `work/fixture/`
//! and the agent edits only the copy. This file must stay buggy.

/// Sales tax applied to the discounted amount, in percent.
pub const TAX_PERCENT: i64 = 9;

/// Checkout total in cents.
///
/// Spec (see README.md): apply the percentage discount first, then
/// add TAX_PERCENT tax on the discounted amount. Integer cents,
/// truncating division.
pub fn checkout_total(subtotal_cents: i64, discount_percent: i64) -> i64 {
    let discounted = subtotal_cents - discount_percent;
    discounted + subtotal_cents * TAX_PERCENT / 100
}

#[cfg(test)]
mod tests {
    use super::checkout_total;

    #[test]
    fn ten_percent_discount_then_tax() {
        // 100.00 - 10% = 90.00; + 9% tax = 98.10
        assert_eq!(checkout_total(10_000, 10), 9_810);
    }

    #[test]
    fn no_discount_only_tax() {
        // 50.00 + 9% tax = 54.50
        assert_eq!(checkout_total(5_000, 0), 5_450);
    }

    #[test]
    fn quarter_discount_then_tax() {
        // 200.00 - 25% = 150.00; + 9% tax = 163.50
        assert_eq!(checkout_total(20_000, 25), 16_350);
    }

    #[test]
    fn zero_subtotal_is_zero() {
        assert_eq!(checkout_total(0, 50), 0);
    }
}

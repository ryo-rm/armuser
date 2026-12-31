#![forbid(unsafe_code)]

use super::charges::Charges;

#[test]
fn replacing_a_subset_keeps_the_charge_until_the_last_member() -> Result<(), ()> {
    let mut charges = Charges::EMPTY;
    let first = charges.group(3, 100).ok_or(())?;
    let second = charges.group(2, 200).ok_or(())?;
    assert_eq!(charges.credit(&[7, first, second, first, second]), 207);
    assert_eq!(charges.retire(first), 0);
    assert_eq!(charges.credit(&[first, first, second]), 100);
    assert_eq!(charges.retire(second), 0);
    assert_eq!(charges.retire(second), 200);
    assert_eq!(charges.group(2, 300), Some(second));
    assert_eq!(charges.retire(first), 0);
    assert_eq!(charges.retire(first), 100);
    assert_eq!(charges.credit(&[second, second]), 300);
    Ok(())
}

#[test]
fn growing_the_accounts_preserves_live_groups() -> Result<(), ()> {
    let mut charges = Charges::EMPTY;
    let mut groups = [0; 32];
    for (i, group) in (0u32..).zip(&mut groups) {
        *group = charges.group(2, 10 + i).ok_or(())?;
    }
    for (i, &group) in (0u32..32).zip(&groups).rev() {
        assert_eq!(charges.retire(group), 0);
        assert_eq!(charges.retire(group), 10 + u64::from(i));
    }
    Ok(())
}

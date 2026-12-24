//! The versions of the dependencies and of the provides, compared like rpm.
//!
//! They are written like in a spec, as `>= 1:2.0-3`, or empty without a
//! version. A `%` stands for a version or a release that specls can't resolve.

use std::cmp::Ordering;

use crate::conditions::rpmvercmp;

/// The epoch, the version and the release of `evr`.
fn parse(evr: &str) -> (u64, &str, Option<&str>) {
    let (epoch, rest) = evr.split_once(':').unwrap_or(("0", evr));
    let (version, release) =
        rest.rsplit_once('-').map_or((rest, None), |(version, release)| (version, Some(release)));
    (epoch.parse().unwrap_or(0), version, release)
}

pub fn compare(a: &str, b: &str) -> Ordering {
    let ((ea, va, ra), (eb, vb, rb)) = (parse(a), parse(b));
    ea.cmp(&eb)
        .then_with(|| rpmvercmp(va, vb))
        .then_with(|| rpmvercmp(ra.unwrap_or(""), rb.unwrap_or("")))
}

/// Whether a provide of version `provided` satisfies a dependency on version
/// `required`, or may satisfy it when a part of them is not resolved.
pub fn satisfies(required: &str, provided: &str) -> bool {
    // Without a version, one matches all the versions of the other.
    let (Some((r_op, required)), Some((p_op, provided))) =
        (required.split_once(' '), provided.split_once(' '))
    else {
        return true;
    };
    let ((re, rv, rr), (pe, pv, pr)) = (parse(required), parse(provided));
    if rv == "%" || pv == "%" {
        return true;
    }
    let order = match (re.cmp(&pe).then_with(|| rpmvercmp(rv, pv)), rr, pr) {
        (Ordering::Equal, Some("%"), _) | (Ordering::Equal, _, Some("%")) => return true,
        (Ordering::Equal, Some(rr), Some(pr)) => rpmvercmp(rr, pr),
        // A version without a release is equal to all its releases.
        (Ordering::Equal, None, Some(_)) if r_op.contains('=') => return true,
        (Ordering::Equal, Some(_), None) if p_op.contains('=') => return true,
        (order, ..) => order,
    };
    match order {
        Ordering::Less => r_op.contains('>') || p_op.contains('<'),
        Ordering::Greater => r_op.contains('<') || p_op.contains('>'),
        Ordering::Equal => ['<', '=', '>'].iter().any(|&c| r_op.contains(c) && p_op.contains(c)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The results are those of `rpm -i --test`, with rpm 4.20.
    #[test]
    fn versions_are_satisfied_like_with_rpm() {
        for (required, provided, satisfied) in [
            (">= 2", "", true),
            ("", "= 1", true),
            ("= 2", "= 2-1", true),
            ("> 2", "= 2-1", false),
            ("< 2", "= 2-1", false),
            ("<= 2", "= 2-1", true),
            (">= 2-3", "= 2", true),
            ("> 2-3", "= 2", true),
            ("< 2-3", "= 2", true),
            ("= 2-3", "= 2", true),
            (">= 1:1", "= 2", false),
            (">= 0:2", "= 2-1", true),
            (">= 4", "= 1:3.2", true),
            ("= 3", ">= 2", true),
            ("< 2", ">= 2", false),
            ("<= 2", ">= 2-1", true),
            ("< 2", ">= 1", true),
            ("> 2~rc1", "= 2", true),
            ("= 2-1", "= 2-2", false),
        ] {
            assert_eq!(satisfies(required, provided), satisfied, "{required} by {provided}");
        }
    }

    #[test]
    fn what_is_not_resolved_may_satisfy() {
        assert!(satisfies("= %", "= 1-1"));
        assert!(satisfies("< 2-%", "= 2-1"));
        assert!(satisfies("= 2-1", "= 2-%"));
        assert!(!satisfies("= 3-%", "= 2-%"));
    }

    #[test]
    fn epochs_come_first() {
        assert!(compare("1:1-1", "2-1").is_gt());
        assert!(compare("0:2-1", "2-1").is_eq());
        assert!(compare("2-10", "2-9").is_gt());
    }
}

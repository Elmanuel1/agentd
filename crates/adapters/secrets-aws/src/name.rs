//! Secret and parameter names.
//!
//! A secret name is `<prefix>/<workspace>/<vault>/<credential>`, a parameter
//! name the same after a leading `/`. The key parts are in
//! the id charset ([`SecretKey`] checks them when it is made) and the prefix
//! is checked at connect, so no input can name a secret outside the prefix or
//! in another tenant's path. Neither allows `-`, so no name ends like the
//! `-xxxxxx` suffix Secrets Manager adds to ARNs, and a partial ARN never
//! matches two secrets.

use shared::ports::secrets::{SecretError, SecretKey};

/// The longest prefix: the name stays well inside Secrets Manager's 512.
const PREFIX_MAX: usize = 128;
/// The most segments a parameter prefix has: SSM allows 15 levels, and the
/// key adds 3.
const PARAMETER_PREFIX_SEGMENTS: usize = 12;

/// `prefix` is 1 to 128 characters of `/`-separated segments, each of ASCII
/// letters, digits and `_`.
pub(crate) fn check_prefix(prefix: &str) -> Result<(), SecretError> {
    prefix_problem(prefix).map_or(Ok(()), |problem| Err(SecretError::Backend(problem)))
}

fn prefix_problem(prefix: &str) -> Option<String> {
    let segments_ok =
        prefix.split('/').all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
    (prefix.len() > PREFIX_MAX || !segments_ok).then(|| {
        format!(
            "the secret name prefix `{prefix}` must be 1 to {PREFIX_MAX} characters of `/`-separated \
             segments of ASCII letters, digits and `_`"
        )
    })
}

/// Why `prefix` cannot start parameter names, if it cannot: beyond a secret
/// name prefix's rules, SSM reserves names starting `aws` or `ssm` in any
/// letter case, and a prefix has at most 12 segments.
pub(crate) fn parameter_prefix_problem(prefix: &str) -> Option<String> {
    let reserved =
        prefix.get(..3).is_some_and(|s| s.eq_ignore_ascii_case("aws") || s.eq_ignore_ascii_case("ssm"));
    let too_deep = prefix.split('/').count() > PARAMETER_PREFIX_SEGMENTS;
    prefix_problem(prefix)
        .or_else(|| {
            reserved.then(|| {
                format!("the parameter prefix `{prefix}` starts with `aws` or `ssm`, which SSM reserves")
            })
        })
        .or_else(|| {
            too_deep.then(|| {
                format!("the parameter prefix `{prefix}` has more than {PARAMETER_PREFIX_SEGMENTS} segments")
            })
        })
}

pub(crate) fn secret_name(prefix: &str, key: &SecretKey) -> String {
    format!("{prefix}/{key}")
}

pub(crate) fn parameter_name(prefix: &str, key: &SecretKey) -> String {
    format!("/{prefix}/{key}")
}

/// The key a listed secret or parameter `name` under `under` holds, and when it was written; none for
/// a name that is not one of agentd's keys.
pub(crate) fn stored(
    name: Option<&str>,
    under: &str,
    written: Option<&aws_smithy_types::DateTime>,
) -> Option<shared::ports::secrets::Stored<SecretKey>> {
    let key = name?.strip_prefix(under)?.parse().ok()?;
    let written = written?;
    let written_at = shared::Timestamp::from_unix(written.secs(), written.subsec_nanos())?;
    Some(shared::ports::secrets::Stored { key, written_at })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_the_prefix_then_the_key() {
        let key = SecretKey::new("wrkspc_01a", "vlt_01b", "cred_01c").unwrap();
        assert_eq!(secret_name("agentd/prod", &key), "agentd/prod/wrkspc_01a/vlt_01b/cred_01c");
    }

    #[test]
    fn a_listed_name_reads_back_as_its_key_and_others_are_passed_over() {
        let at = aws_smithy_types::DateTime::from_secs(1_700_000_000);
        let read =
            stored(Some("agentd/prod/wrkspc_01a/vlt_01b/cred_01c"), "agentd/prod/", Some(&at)).unwrap();
        assert_eq!(read.key, SecretKey::new("wrkspc_01a", "vlt_01b", "cred_01c").unwrap());
        assert_eq!(read.written_at.as_datetime().timestamp(), 1_700_000_000);
        assert!(stored(Some("other/wrkspc_01a/vlt_01b/cred_01c"), "agentd/prod/", Some(&at)).is_none());
        assert!(stored(Some("agentd/prod/not-a-key"), "agentd/prod/", Some(&at)).is_none());
        assert!(stored(Some("agentd/prod/wrkspc_01a/vlt_01b/cred_01c"), "agentd/prod/", None).is_none());
    }

    #[test]
    fn a_prefix_takes_only_plain_segments() {
        for good in ["agentd", "agentd/prod", "a_b/C9", &"a".repeat(PREFIX_MAX)] {
            assert!(check_prefix(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "/agentd",
            "agentd/",
            "a//b",
            "a/../b",
            "a/./b",
            "agentd*",
            "agent?",
            "a-b",
            "a b",
            "agentd\n",
            "é",
            &"a".repeat(PREFIX_MAX + 1),
        ] {
            assert!(matches!(check_prefix(bad), Err(SecretError::Backend(_))), "{bad:?}");
        }
    }

    #[test]
    fn a_parameter_prefix_keeps_clear_of_ssm_reserved_names_and_its_level_limit() {
        let twelve = ["a"; 12].join("/");
        for good in ["agentd", "agentd/prod", "my_aws", twelve.as_str()] {
            assert_eq!(parameter_prefix_problem(good), None, "{good}");
        }
        let thirteen = ["a"; 13].join("/");
        for bad in ["aws", "AWS/x", "Aws_x", "ssm", "SSM/agentd", "sSmx", "a//b", "", thirteen.as_str()] {
            assert!(parameter_prefix_problem(bad).is_some(), "{bad:?}");
        }
        let key = SecretKey::new("wrkspc_01a", "vlt_01b", "cred_01c").unwrap();
        assert_eq!(parameter_name("agentd", &key), "/agentd/wrkspc_01a/vlt_01b/cred_01c");
    }
}

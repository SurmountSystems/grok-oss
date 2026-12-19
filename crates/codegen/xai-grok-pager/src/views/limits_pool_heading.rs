//! Pool heading and account-tab plan-row titles for `/limits`.
//!
//! Heading rules: every known plan is `Some` and equal → `"{plan} pool:"`;
//! mixed `Some`s, any `None`, or empty → `"Account pool:"`. No printout
//! parenthetical. Account-tab titles use the detected plan, not a hardcoded
//! SuperGrok Heavy string.

use xai_grok_shell::auth::SupergrokAccountRole;

/// Pool section heading from per-account detected plans.
pub fn pool_heading(plans: &[Option<&str>]) -> String {
    if plans.is_empty() {
        return "Account pool:".to_string();
    }
    let mut shared: Option<&str> = None;
    for plan in plans {
        let Some(name) = *plan else {
            return "Account pool:".to_string();
        };
        match shared {
            None => shared = Some(name),
            Some(prev) if prev == name => {}
            Some(_) => return "Account pool:".to_string(),
        }
    }
    match shared {
        Some(name) => format!("{name} pool:"),
        None => "Account pool:".to_string(),
    }
}

/// Account-tab meter title for `role` and that tab's detected plan.
pub fn account_plan_row_title(role: SupergrokAccountRole, plan: Option<&str>) -> String {
    let role_word = match role {
        SupergrokAccountRole::Business => "Business",
        SupergrokAccountRole::Personal => "Personal",
    };
    match plan.map(str::trim).filter(|s| !s.is_empty()) {
        Some(plan) => format!("{role_word} {plan}"),
        None => role_word.to_string(),
    }
}

/// JWT `plan_name` / `planName` / `plan`, else `config_label`. Never maps `tier`.
pub fn plan_from_jwt_and_config(jwt: &str, config_label: Option<&str>) -> Option<String> {
    xai_grok_shell::auth::detect_plan(jwt, config_label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_heading_cursor_ultra_when_every_account_is_cursor_ultra() {
        assert_eq!(
            pool_heading(&[Some("Cursor Ultra"), Some("Cursor Ultra")]),
            "Cursor Ultra pool:"
        );
    }

    #[test]
    fn pool_heading_supergrok_heavy_when_every_account_is_supergrok_heavy() {
        assert_eq!(
            pool_heading(&[Some("SuperGrok Heavy"), Some("SuperGrok Heavy")]),
            "SuperGrok Heavy pool:"
        );
    }

    #[test]
    fn pool_heading_arbitrary_plan_when_every_account_shares_it() {
        assert_eq!(
            pool_heading(&[Some("Team Pro"), Some("Team Pro")]),
            "Team Pro pool:"
        );
    }

    #[test]
    fn pool_heading_account_pool_when_plans_are_mixed() {
        assert_eq!(
            pool_heading(&[Some("Cursor Ultra"), Some("SuperGrok Heavy")]),
            "Account pool:"
        );
    }

    #[test]
    fn pool_heading_account_pool_when_plans_differ() {
        assert_eq!(
            pool_heading(&[Some("Cursor Ultra"), Some("Team Pro")]),
            "Account pool:"
        );
    }

    #[test]
    fn pool_heading_account_pool_when_plan_unknown() {
        assert_eq!(pool_heading(&[None, None]), "Account pool:");
        assert_eq!(pool_heading(&[]), "Account pool:");
    }

    #[test]
    fn pool_heading_account_pool_when_any_plan_is_unknown() {
        assert_eq!(pool_heading(&[Some("Cursor Ultra"), None]), "Account pool:");
    }

    #[test]
    fn pool_heading_account_pool_for_tier_5_without_plan_name_claim() {
        // detect_plan returns None for JWT `tier: 5` with no plan-name claim
        // and no config label. Heading must not invent SuperGrok Heavy.
        assert_eq!(pool_heading(&[None, None]), "Account pool:");
        assert!(!pool_heading(&[None, None]).contains("SuperGrok"));
    }

    #[test]
    fn pool_heading_cursor_ultra_from_config_label() {
        assert_eq!(
            pool_heading(&[Some("Cursor Ultra"), Some("Cursor Ultra")]),
            "Cursor Ultra pool:"
        );
    }

    #[test]
    fn pool_heading_account_pool_when_config_labels_are_mixed() {
        assert_eq!(
            pool_heading(&[Some("Cursor Ultra"), Some("SuperGrok Heavy")]),
            "Account pool:"
        );
    }

    #[test]
    fn pool_heading_has_no_client_printout_disclaimer() {
        let heading = pool_heading(&[Some("Cursor Ultra"), Some("Cursor Ultra")]);
        assert!(
            !heading.contains("client printout") && !heading.contains("not xAI billing truth"),
            "pool heading must not carry the printout parenthetical: {heading}"
        );
        let unknown = pool_heading(&[None]);
        assert!(
            !unknown.contains("client printout") && !unknown.contains("not xAI billing truth"),
            "Account pool heading must not carry the printout parenthetical: {unknown}"
        );
    }

    #[test]
    fn account_tab_plan_row_cursor_ultra() {
        let title = account_plan_row_title(SupergrokAccountRole::Personal, Some("Cursor Ultra"));
        assert!(
            title.contains("Cursor Ultra"),
            "account-tab row must name Cursor Ultra: {title}"
        );
    }

    #[test]
    fn account_tab_plan_row_supergrok_heavy() {
        let title = account_plan_row_title(SupergrokAccountRole::Personal, Some("SuperGrok Heavy"));
        assert!(
            title.contains("SuperGrok Heavy"),
            "account-tab row must name SuperGrok Heavy: {title}"
        );
    }

    #[test]
    fn account_tab_plan_row_arbitrary_plan() {
        assert_eq!(
            account_plan_row_title(SupergrokAccountRole::Personal, Some("Team Pro")),
            "Personal Team Pro"
        );
    }

    #[test]
    fn account_tab_plan_row_personal_cursor_ultra() {
        assert_eq!(
            account_plan_row_title(SupergrokAccountRole::Personal, Some("Cursor Ultra")),
            "Personal Cursor Ultra"
        );
    }

    #[test]
    fn account_tab_plan_row_business_supergrok_heavy() {
        assert_eq!(
            account_plan_row_title(SupergrokAccountRole::Business, Some("SuperGrok Heavy")),
            "Business SuperGrok Heavy"
        );
    }

    #[test]
    fn account_tab_plan_row_unknown_omits_hardcoded_plan() {
        let personal = account_plan_row_title(SupergrokAccountRole::Personal, None);
        let business = account_plan_row_title(SupergrokAccountRole::Business, None);
        assert!(
            !personal.contains("SuperGrok Heavy") && !personal.contains("Cursor Ultra"),
            "unknown personal plan must omit hardcoded plan names: {personal}"
        );
        assert!(
            !business.contains("SuperGrok Heavy") && !business.contains("Cursor Ultra"),
            "unknown business plan must omit hardcoded plan names: {business}"
        );
    }

    #[test]
    fn account_tab_plan_row_omits_supergrok_heavy_for_tier_5_without_plan_name_claim() {
        let title = account_plan_row_title(SupergrokAccountRole::Personal, None);
        assert!(
            !title.contains("SuperGrok Heavy"),
            "tier 5 without a plan-name claim must not paint SuperGrok Heavy: {title}"
        );
    }
}

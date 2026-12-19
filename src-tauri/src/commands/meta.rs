use crate::error::{AppError, AppResult};

fn public_key(key: &str) -> bool {
    matches!(key, "theme" | "profile_name")
}

fn validate_interval(key: &str, value: &str) -> AppResult<()> {
    let max = match key {
        "pnl_autoscan" | "vault_autolock" => (i64::MAX / 60_000) as u64,
        "db_retention_days" => (i64::MAX / 86_400_000) as u64,
        _ => return Ok(()),
    };
    if !value.bytes().all(|c| c.is_ascii_digit()) || !value.parse::<u64>().is_ok_and(|n| n <= max) {
        return Err(AppError::Invalid(format!("{key} must be an integer from 0 to {max}")));
    }
    Ok(())
}

#[tauri::command]
pub fn meta_get(key: String) -> AppResult<Option<String>> {
    if !public_key(&key) && !crate::vault::is_unlocked()? {
        return Err(AppError::VaultLocked);
    }
    // Never expose internal vault salt/verifier material to the frontend.
    match key.as_str() {
        "vault_salt" | "vault_verifier" => Err(crate::error::AppError::Invalid(format!(
            "restricted meta key: {key}"
        ))),
        _ => crate::db::meta_get(&key),
    }
}

#[tauri::command]
pub fn meta_set(key: String, value: String) -> AppResult<()> {
    validate_interval(&key, &value)?;
    // Only allow a small allowlist of keys from the frontend.
    match key.as_str() {
        "profile_name"
        | "sidebar_collapsed"
        | "theme"
        | "pnl_autoscan"
        | "vault_autolock"
        | "db_retention_days" => crate::db::meta_set(&key, &value),
        other => Err(crate::error::AppError::Invalid(format!(
            "unknown meta key: {other}"
        ))),
    }
}

/// Prune append-only tables older than `retention_days` (money trails are
/// never touched — see db::prune_old_data). Manual control for the Settings
/// "Data retention" section; startup auto-prune calls db::prune_old_data
/// directly.
#[tauri::command]
pub fn db_prune(retention_days: i64) -> AppResult<crate::db::PruneReport> {
    if retention_days <= 0 {
        return Err(crate::error::AppError::Invalid(
            "retention must be at least 1 day".into(),
        ));
    }
    crate::db::prune_old_data(retention_days)
}

#[test]
fn only_display_preferences_are_public_and_intervals_are_bounded() {
    assert!(public_key("theme") && public_key("profile_name"));
    assert!(!public_key("vault_verifier"));
    for key in ["pnl_autoscan", "vault_autolock", "db_retention_days"] {
        assert!(!public_key(key));
        for value in ["", "-1", "1.5", "NaN", " 3", "18446744073709551615"] {
            assert!(validate_interval(key, value).is_err());
        }
        for value in ["0", "15", "365"] {
            assert!(validate_interval(key, value).is_ok());
        }
    }
}

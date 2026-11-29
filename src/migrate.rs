//! Migration du dossier de données après le renommage de l'application.
//!
//! Pourquoi : le programme s'appelait `hash_checker` ; son dossier portable
//! (`hash_checker-data`) contient les réglages, langues et journaux de
//! l'utilisateur. Sans reprise, la mise à jour vers `rusty_hcheck` repartirait
//! d'un dossier vide et ferait « perdre » ces données.

use std::path::Path;

/// Ancien identifiant de l'application (avant le renommage en `rusty_hcheck`).
pub const LEGACY_APP_ID: &str = "hash_checker";

/// Si `new` n'existe pas et `old` existe, déplace `old` vers `new` (renommage, ou copie
/// récursive si le renommage échoue). Renvoie `true` si une migration a eu lieu.
/// Ne touche jamais à un dossier `new` déjà présent.
pub fn migrate_dir(old: &Path, new: &Path) -> bool {
    if new.exists() || !old.is_dir() {
        return false;
    }
    if std::fs::rename(old, new).is_ok() {
        return true;
    }
    // Repli (ex. volumes différents) : copie, l'ancien dossier est conservé.
    copy_dir(old, new).is_ok()
}

fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Migre les anciens dossiers de données (portable à côté de l'exécutable, et dossier de
/// repli de la configuration utilisateur) vers les noms actuels. À appeler au démarrage,
/// avant toute lecture du dossier de données.
pub fn migrate_legacy_data(app_id: &str) {
    if let Some(exe_dir) = rusty_core::paths::exe_dir() {
        migrate_dir(
            &exe_dir.join(format!("{LEGACY_APP_ID}-data")),
            &exe_dir.join(format!("{app_id}-data")),
        );
    }
    if let Some(cfg) = dirs_config() {
        let base = cfg.join("rusty-suite");
        migrate_dir(&base.join(LEGACY_APP_ID), &base.join(app_id));
    }
}

/// Dossier de configuration de l'utilisateur (même repli que `rusty_core::paths`).
fn dirs_config() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    let var = "APPDATA";
    #[cfg(not(windows))]
    let var = "XDG_CONFIG_HOME";
    std::env::var_os(var).map(std::path::PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("rusty_hcheck_migrate_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn migre_l_ancien_dossier() {
        let base = tmp("ok");
        let (old, new) = (base.join("hash_checker-data"), base.join("rusty_hcheck-data"));
        std::fs::create_dir_all(old.join("sub")).unwrap();
        std::fs::write(old.join("profiles.toml"), "x").unwrap();
        std::fs::write(old.join("sub").join("a"), "y").unwrap();
        assert!(migrate_dir(&old, &new));
        assert_eq!(std::fs::read_to_string(new.join("profiles.toml")).unwrap(), "x");
        assert!(new.join("sub").join("a").is_file());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn ne_touche_pas_un_dossier_existant() {
        let base = tmp("exists");
        let (old, new) = (base.join("old"), base.join("new"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(old.join("f"), "x").unwrap();
        assert!(!migrate_dir(&old, &new));
        assert!(!new.join("f").exists());
        assert!(!migrate_dir(&base.join("absent"), &base.join("n2")));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn copie_recursive_de_repli() {
        let base = tmp("copy");
        let (old, new) = (base.join("old"), base.join("new"));
        std::fs::create_dir_all(old.join("d")).unwrap();
        std::fs::write(old.join("d").join("f"), "z").unwrap();
        copy_dir(&old, &new).unwrap();
        assert!(new.join("d").join("f").is_file());
        let _ = std::fs::remove_dir_all(base);
    }
}

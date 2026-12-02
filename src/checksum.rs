// =============================================================================
// checksum.rs — Recherche et parsing des fichiers checksum
//
// Ce module gère tout ce qui concerne les fichiers de vérification d'intégrité :
//   1. Recherche automatique d'un fichier checksum dans le même répertoire
//      que le fichier cible (plusieurs stratégies par ordre de priorité)
//   2. Détection de l'algorithme depuis le nom/extension du fichier checksum
//   3. Lecture et parsing du fichier checksum (formats GNU coreutils et variantes)
//   4. Recherche de la ligne correspondant au fichier cible dans la liste
//
// Formats de fichiers checksum supportés :
//   - "<hash>  <fichier>"  (format sha256sum / md5sum standard Linux)
//   - "<hash> *<fichier>"  (mode binaire, le * est ignoré)
//   - "<fichier>:<hash>"   (format alternatif)
//   - "<fichier>=<hash>"   (format alternatif)
// =============================================================================

use std::fs;
use std::path::{Path, PathBuf};

use crate::hasher::Algorithm;
use crate::language::Msg;

// -----------------------------------------------------------------------------
// Structure représentant une ligne parsée dans un fichier checksum.
// Un fichier comme SHA256SUMS peut contenir des dizaines d'entrées,
// une par ligne, chacune associant un hash à un nom de fichier.
// -----------------------------------------------------------------------------
#[derive(Debug, Clone)]
pub struct ChecksumEntry {
    pub hash: String,              // Valeur du hash en hexadécimal minuscule
    pub filename: String,          // Nom du fichier tel qu'écrit dans le checksum
    pub algorithm: Option<Algorithm>, // Algorithme déduit (peut être None si inconnu)
}

// Extensions de fichiers checksum reconnues, en minuscules uniquement.
// Dans find_checksum_file, on teste chaque extension en minuscule ET en majuscule
// pour couvrir Linux (sensible à la casse) sans dupliquer la liste ici.
const KNOWN_EXTENSIONS: &[(&str, Algorithm)] = &[
    ("md5",    Algorithm::Md5),
    ("sha1",   Algorithm::Sha1),
    ("sha256", Algorithm::Sha256),
    ("sha384", Algorithm::Sha384),
    ("sha512", Algorithm::Sha512),
];

// Noms de fichiers checksum génériques souvent distribués avec les téléchargements.
// Exemples : distributions Linux (SHA256SUMS), projets open-source (checksums.txt).
const KNOWN_FILENAMES: &[&str] = &[
    "checksums.txt",
    "CHECKSUMS",
    "CHECKSUMS.txt",
    "SHA256SUMS",
    "SHA512SUMS",
    "SHA1SUMS",
    "MD5SUMS",
    "sha256sums",
    "sha512sums",
    "sha1sums",
    "md5sums",
    "checksum.txt",
    "checksum.sha256",
    "checksum.md5",
];

// -----------------------------------------------------------------------------
// Cherche automatiquement un fichier checksum dans le répertoire du fichier cible.
//
// Ordre de priorité (du plus spécifique au plus générique) :
//   1. <nom_complet_du_fichier>.<algo>  →  ubuntu-24.04.iso.sha256
//   2. <nom_sans_extension>.<algo>      →  ubuntu-24.04.sha256
//   3. Noms génériques connus           →  SHA256SUMS, checksums.txt, etc.
//   4. Contenu des fichiers voisins     →  « hash.txt », « download_infos »… : fichier
//      .txt ou sans extension (souvent téléchargé à côté, mal nommé) dont le contenu est
//      une liste d'empreintes (voir `scan_for_checksum_content`)
//
// S'arrête à la première correspondance trouvée.
// Retourne None si aucun fichier checksum n'est détecté.
// -----------------------------------------------------------------------------
pub fn find_checksum_file(target: &Path) -> Option<PathBuf> {
    let dir = target.parent()?;
    let stem = target.file_name()?.to_string_lossy(); // Nom complet : "ubuntu.iso"

    // Priorité 1 : cherche "ubuntu.iso.sha256" et "ubuntu.iso.SHA256", etc.
    // On teste minuscule ET majuscule au moment de la recherche,
    // sans dupliquer la liste KNOWN_EXTENSIONS (qui ne contient que des minuscules).
    for (ext, _) in KNOWN_EXTENSIONS {
        for variant in [ext.to_string(), ext.to_uppercase()] {
            let candidate = dir.join(format!("{}.{}", stem, variant));
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }

    // Priorité 2 : cherche "ubuntu.sha256" / "ubuntu.SHA256" (sans l'extension .iso)
    if let Some(file_stem) = target.file_stem() {
        let file_stem = file_stem.to_string_lossy();
        for (ext, _) in KNOWN_EXTENSIONS {
            for variant in [ext.to_string(), ext.to_uppercase()] {
                let candidate = dir.join(format!("{}.{}", file_stem, variant));
                if candidate.exists() {
                    return Some(candidate);
                }
            }
        }
    }

    // Priorité 3 : noms de fichiers génériques (SHA256SUMS, sha256sums, etc.)
    // Ces noms sont des fichiers distincts sur Linux → on les garde tous explicitement.
    for name in KNOWN_FILENAMES {
        let candidate = dir.join(name);
        if candidate.exists() {
            return Some(candidate);
        }
    }

    // Priorité 4 : fichiers voisins dont le contenu ressemble à une liste d'empreintes.
    scan_for_checksum_content(dir, target)
}

// Extensions des fichiers voisins lus à la priorité 4 (en plus des fichiers sans extension).
const CONTENT_EXTENSIONS: &[&str] = &["txt", "sum", "sums", "hash", "hashes", "checksum", "checksums", "digest", "digests"];

// Taille maximale d'un fichier voisin lu à la priorité 4 : une liste d'empreintes est petite.
const CONTENT_MAX_BYTES: u64 = 1024 * 1024;

// Longueurs d'empreinte acceptées à la priorité 4 (MD5, SHA-1, SHA-224, SHA-256,
// SHA-384, SHA-512) : un simple nombre hexadécimal court (CRC32) ne suffit pas pour
// prendre un fichier quelconque pour une liste d'empreintes.
const DIGEST_LENGTHS: &[usize] = &[32, 40, 56, 64, 96, 128];

// -----------------------------------------------------------------------------
// Cherche, parmi les fichiers voisins (.txt ou sans extension, 1 Mo au plus), celui dont
// le contenu est une liste d'empreintes. Préférence :
//   1. une ligne nomme le fichier cible ;
//   2. sinon, une seule empreinte dans le fichier (fichier dédié à un seul fichier).
// À égalité, le fichier modifié le plus récemment (le dernier téléchargé).
// -----------------------------------------------------------------------------
pub fn scan_for_checksum_content(dir: &Path, target: &Path) -> Option<PathBuf> {
    let target_name = target.file_name()?.to_string_lossy().to_lowercase();
    let mut best: Option<(u8, std::time::SystemTime, PathBuf)> = None;
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() || meta.len() > CONTENT_MAX_BYTES || meta.len() == 0 || path == target {
            continue;
        }
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase());
        if !ext.as_deref().map_or(true, |e| CONTENT_EXTENSIONS.contains(&e)) {
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else { continue }; // binaire : ignoré
        let entries: Vec<ChecksumEntry> = content
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .filter_map(|l| parse_line(l, None))
            .filter(|e| DIGEST_LENGTHS.contains(&e.hash.len()))
            .collect();
        let names_target = entries.iter().any(|e| {
            Path::new(&e.filename).file_name().map(|n| n.to_string_lossy().to_lowercase()) == Some(target_name.clone())
        });
        let score = if names_target { 2 } else if entries.len() == 1 { 1 } else { continue };
        let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().map_or(true, |(s, m, _)| (score, modified) > (*s, *m)) {
            best = Some((score, modified, path));
        }
    }
    best.map(|(_, _, p)| p)
}

// -----------------------------------------------------------------------------
// Détecte l'algorithme de hash depuis l'extension ou le nom du fichier checksum.
//
// Exemples :
//   "fichier.sha256"  → SHA-256
//   "SHA256SUMS"      → SHA-256 (détecté depuis le nom)
//   "checksums.txt"   → None (impossible à deviner depuis le nom seul)
// -----------------------------------------------------------------------------
pub fn detect_algorithm_from_file(path: &Path) -> Option<Algorithm> {
    // Pas d'extension (« SHA256SUMS ») : on passe directement à la lecture du nom.
    // (Auparavant, `?` sur l'extension arrêtait la fonction avant ce test.)
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "md5"    => Some(Algorithm::Md5),
        "sha1"   => Some(Algorithm::Sha1),
        "sha224" => Some(Algorithm::Sha224),
        "sha256" => Some(Algorithm::Sha256),
        "sha384" => Some(Algorithm::Sha384),
        "sha512" => Some(Algorithm::Sha512),
        _ => {
            // L'extension n'est pas révélatrice, on tente depuis le nom complet
            // ex: "SHA256SUMS" → contient "SHA256" → SHA-256
            let name = path.file_name()?.to_string_lossy().to_uppercase();
            if name.contains("SHA512") { return Some(Algorithm::Sha512); }
            if name.contains("SHA384") { return Some(Algorithm::Sha384); }
            if name.contains("SHA256") { return Some(Algorithm::Sha256); }
            if name.contains("SHA224") { return Some(Algorithm::Sha224); }
            if name.contains("SHA1")   { return Some(Algorithm::Sha1); }
            if name.contains("MD5")    { return Some(Algorithm::Md5); }
            None // Impossible à déterminer depuis le nom
        }
    }
}

// -----------------------------------------------------------------------------
// Lit un fichier checksum et retourne la liste de toutes les entrées valides.
//
// Ignore les lignes vides et les commentaires (commençant par #).
// Utilise `detect_algorithm_from_file` pour donner un indice à chaque ligne.
// Retourne une erreur si le fichier est illisible ou ne contient rien de valide.
// -----------------------------------------------------------------------------
pub fn parse_checksum_file(path: &Path) -> Result<Vec<ChecksumEntry>, Msg> {
    let content = fs::read_to_string(path)
        .map_err(|e| Msg::new("checksum_read_error").arg("error", e.to_string()))?;

    // On donne un "hint" d'algorithme à toutes les lignes du fichier
    // basé sur son nom/extension (ex: SHA256SUMS → on sait que c'est SHA-256)
    let algo_hint = detect_algorithm_from_file(path);
    let mut entries = Vec::new();

    for line in content.lines() {
        let line = line.trim();
        // Ignore les lignes vides et les commentaires (#)
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Tente de parser la ligne selon les formats connus
        if let Some(entry) = parse_line(line, algo_hint.clone()) {
            entries.push(entry);
        }
    }

    if entries.is_empty() {
        Err(Msg::new("checksum_no_entries"))
    } else {
        Ok(entries)
    }
}

// -----------------------------------------------------------------------------
// Tente de parser une ligne d'un fichier checksum.
//
// Formats reconnus (par ordre de tentative) :
//   Format 1 : "a1b2c3...  ubuntu.iso"  ou  "a1b2c3... *ubuntu.iso"
//              (standard GNU coreutils — sha256sum, md5sum, etc.)
//   Format 2 : "ubuntu.iso:a1b2c3..."  ou  "ubuntu.iso=a1b2c3..."
//              (format alternatif utilisé par certains outils Windows)
//
// Retourne None si la ligne ne correspond à aucun format connu.
// -----------------------------------------------------------------------------
fn parse_line(line: &str, algo_hint: Option<Algorithm>) -> Option<ChecksumEntry> {
    // ── Format 0 : empreinte seule sur la ligne (fichier « app.exe.sha256 » d'une
    //    seule valeur) ; elle vaut pour le fichier cible (une seule entrée). ────────
    if is_valid_hex(line) && DIGEST_LENGTHS.contains(&line.len()) {
        return Some(ChecksumEntry {
            hash: line.to_lowercase(),
            filename: String::new(),
            algorithm: algo_hint.or_else(|| Algorithm::from_hash_len(line)),
        });
    }

    // ── Format 1 : "<hash>  <fichier>" ────────────────────────────────────────
    let parts: Vec<&str> = line.splitn(2, ' ').collect();
    if parts.len() == 2 {
        let hash = parts[0].trim();
        // Le * devant le nom indique le mode binaire — on l'ignore
        let filename = parts[1].trim().trim_start_matches('*');
        if is_valid_hex(hash) {
            let algorithm = algo_hint
                .clone()
                .or_else(|| Algorithm::from_hash_len(hash)); // Deviner depuis la longueur si pas d'indice
            return Some(ChecksumEntry {
                hash: hash.to_lowercase(), // Normalise en minuscules pour la comparaison
                filename: filename.to_string(),
                algorithm,
            });
        }
    }

    // ── Format 2 : "<fichier>:<hash>" ou "<fichier>=<hash>" ──────────────────
    for sep in [':', '='] {
        if let Some((filename, hash)) = line.split_once(sep) {
            let hash = hash.trim();
            let filename = filename.trim();
            if is_valid_hex(hash) {
                let algorithm = algo_hint
                    .clone()
                    .or_else(|| Algorithm::from_hash_len(hash));
                return Some(ChecksumEntry {
                    hash: hash.to_lowercase(),
                    filename: filename.to_string(),
                    algorithm,
                });
            }
        }
    }

    None // Ligne non reconnue, elle sera ignorée
}

// -----------------------------------------------------------------------------
// Cherche dans la liste d'entrées celle qui correspond au fichier cible.
//
// Stratégie :
//   1. Correspondance exacte sur le nom de fichier (insensible à la casse)
//   2. Si le fichier checksum ne contient qu'une seule entrée, on l'utilise
//      directement (cas d'un fichier checksum dédié à un seul fichier)
//
// Retourne None si aucune correspondance n'est trouvée et qu'il y a
// plusieurs entrées (ambiguïté impossible à résoudre automatiquement).
// -----------------------------------------------------------------------------
pub fn find_entry_for_file<'a>(
    entries: &'a [ChecksumEntry],
    target: &Path,
) -> Option<&'a ChecksumEntry> {
    let target_name = target.file_name()?.to_string_lossy().to_lowercase();

    // Correspondance exacte sur le nom de fichier (insensible à la casse)
    entries.iter().find(|e| {
        let entry_name = Path::new(&e.filename)
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        entry_name == target_name
    })
    // Fallback : fichier checksum ne contenant qu'une seule ligne → on l'utilise
    .or_else(|| if entries.len() == 1 { entries.first() } else { None })
}

// -----------------------------------------------------------------------------
// Valide qu'une chaîne ressemble à un hash hexadécimal.
// Critères : non vide, au moins 8 caractères, uniquement des chiffres hex (0-9, a-f, A-F).
// -----------------------------------------------------------------------------
fn is_valid_hex(s: &str) -> bool {
    !s.is_empty()
        && s.len() >= 8
        && s.chars().all(|c| c.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA256: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hcheck_{}_{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn parses_standard_alternative_and_lone_hash_lines() {
        let e = parse_line(&format!("{SHA256}  setup.exe"), None).unwrap();
        assert_eq!((e.filename.as_str(), e.algorithm), ("setup.exe", Some(Algorithm::Sha256)));
        assert_eq!(parse_line(&format!("{SHA256} *setup.exe"), None).unwrap().filename, "setup.exe");
        assert_eq!(parse_line(&format!("setup.exe:{}", SHA256.to_uppercase()), None).unwrap().hash, SHA256);
        let lone = parse_line(SHA256, None).unwrap();
        assert!(lone.filename.is_empty() && lone.algorithm == Some(Algorithm::Sha256));
        assert!(parse_line("Bonjour, ceci est un texte", None).is_none());
    }

    #[test]
    fn known_names_come_first() {
        let d = dir("known");
        let target = d.join("app.exe");
        fs::write(&target, b"x").unwrap();
        fs::write(d.join("SHA256SUMS"), format!("{SHA256}  app.exe\n")).unwrap();
        fs::write(d.join("app.exe.sha256"), SHA256).unwrap();
        assert_eq!(find_checksum_file(&target), Some(d.join("app.exe.sha256")));
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn badly_named_neighbour_is_found_by_its_content() {
        let d = dir("content");
        let target = d.join("rusty_seal.exe");
        fs::write(&target, b"x").unwrap();
        fs::write(d.join("notes.txt"), "Merci pour le téléchargement !\n").unwrap();
        fs::write(d.join("liste-autre.txt"), format!("{SHA256}  autre.zip\n{SHA256}  encore.zip\n")).unwrap();
        fs::write(d.join("download_infos"), format!("# empreintes\n{SHA256}  rusty_seal.exe\n{SHA256}  rusty_seal-linux\n")).unwrap();
        fs::write(d.join("image.png"), format!("{SHA256}  rusty_seal.exe")).unwrap();
        assert_eq!(find_checksum_file(&target), Some(d.join("download_infos")));
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn single_hash_file_is_used_when_no_file_names_the_target() {
        let d = dir("single");
        let target = d.join("outil.zip");
        fs::write(&target, b"x").unwrap();
        fs::write(d.join("empreinte.txt"), format!("{SHA256}\n")).unwrap();
        assert_eq!(find_checksum_file(&target), Some(d.join("empreinte.txt")));
        let entries = parse_checksum_file(&d.join("empreinte.txt")).unwrap();
        assert_eq!(find_entry_for_file(&entries, &target).unwrap().hash, SHA256);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn nothing_found_in_an_unrelated_folder() {
        let d = dir("none");
        let target = d.join("a.bin");
        fs::write(&target, b"x").unwrap();
        fs::write(d.join("readme.txt"), "texte sans empreinte\ncafe1234\n").unwrap();
        assert_eq!(find_checksum_file(&target), None);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn algorithm_is_read_from_the_file_name() {
        assert_eq!(detect_algorithm_from_file(Path::new("x.sha512")), Some(Algorithm::Sha512));
        assert_eq!(detect_algorithm_from_file(Path::new("MD5SUMS")), Some(Algorithm::Md5));
        assert_eq!(detect_algorithm_from_file(Path::new("checksums.txt")), None);
    }
}

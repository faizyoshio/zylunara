//! Update decisions, signed-manifest model, journal recovery, and the
//! small auditable crypto primitives they need (Phase 8).
//!
//! Trust model (see docs/RELEASING.md): an update is offered only
//! when a detached Ed25519 signature over the manifest verifies
//! against a public key embedded in the binary, and the downloaded
//! payload's SHA-256 matches the signed manifest. Nothing is
//! executed or swapped before both checks pass. Update *checking*
//! is opt-in (`update_check`, default off), check-only, at most
//! daily, with no telemetry and no identifiers — the host performs
//! a plain HTTPS GET of two static files when (and only when) the
//! user turned it on. There is deliberately no network code in
//! core; the host feeds bytes in and core owns every decision.
//!
//! Crypto choice: SHA-256, SHA-512, and Ed25519 *verification*
//! are implemented here in safe, dependency-free Rust so the
//! whole update path stays auditable in one file and core keeps
//! its zero-dependency rule. Verification only — no signing, no
//! secret keys, no randomness — which keeps the dangerous half
//! of cryptography out of the shipped binary. Known-answer tests
//! below pin SHA-256/SHA-512 (FIPS 180-4 examples) and Ed25519
//! (RFC 8032 test vector 1, plus tamper cases). This is not
//! constant-time code; it only ever handles public data
//! (manifests, signatures, payload hashes), so timing leaks
//! nothing secret.

use std::cmp::Ordering;
use std::fmt;

/// Version of this build, from the workspace `Cargo.toml`.
/// 0.8.0 = all eight roadmap phases built; 1.0.0 is reserved for
/// after Mason's Windows manual test passes (see CHANGELOG.md).
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Embedded Ed25519 public keys for update-manifest signatures:
/// primary + standby (rotation, see docs/RELEASING.md).
///
/// Deliberately EMPTY in this build: Mason has not generated the
/// offline signing keypair yet, so no manifest can verify and the
/// updater can never offer anything — fail-closed by construction
/// rather than trusting a placeholder key. Before the first
/// public release, generate the keypair offline, embed the public
/// key(s) here, and sign `zylunara-update.toml` with the private
/// key that never enters the repo or CI.
pub const UPDATE_PUBKEYS: &[[u8; 32]] = &[];

// ---------------------------------------------------------------------------
// Semantic version (subset)
// ---------------------------------------------------------------------------

/// `MAJOR.MINOR.PATCH` with an optional `-prerelease` tag.
/// Build metadata (`+...`) is rejected: update versions must be
/// unambiguous, and nothing in this project emits metadata.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    pub prerelease: Option<String>,
}

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.trim().strip_prefix('v').unwrap_or(text.trim());
        if text.is_empty() || text.contains('+') || text.len() > 64 {
            return None;
        }
        let (core, prerelease) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let mut parts = core.split('.');
        let mut numbers = [0u32; 3];
        for slot in &mut numbers {
            let part = parts.next()?;
            // No empty parts, no leading zeros ("01"), digits only.
            if part.is_empty()
                || !part.bytes().all(|b| b.is_ascii_digit())
                || (part.len() > 1 && part.starts_with('0'))
            {
                return None;
            }
            *slot = part.parse().ok()?;
        }
        if parts.next().is_some() {
            return None;
        }
        let prerelease = match prerelease {
            None => None,
            Some(pre) => {
                if pre.is_empty()
                    || pre.split('.').any(|id| {
                        id.is_empty()
                            || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                            || (id.len() > 1
                                && id.starts_with('0')
                                && id.bytes().all(|b| b.is_ascii_digit()))
                    })
                {
                    return None;
                }
                Some(pre.to_string())
            }
        };
        Some(Version {
            major: numbers[0],
            minor: numbers[1],
            patch: numbers[2],
            prerelease,
        })
    }

    pub fn current() -> Version {
        // CURRENT_VERSION comes from Cargo.toml and is covered by
        // a test; the fallback keeps this panic-free regardless.
        Version::parse(CURRENT_VERSION).unwrap_or(Version {
            major: 0,
            minor: 0,
            patch: 0,
            prerelease: None,
        })
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(pre) = &self.prerelease {
            write!(f, "-{pre}")?;
        }
        Ok(())
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let core =
            (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch));
        if core != Ordering::Equal {
            return core;
        }
        // Semver: a prerelease sorts before the release itself.
        match (&self.prerelease, &other.prerelease) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => {
                let mut a_ids = a.split('.');
                let mut b_ids = b.split('.');
                loop {
                    match (a_ids.next(), b_ids.next()) {
                        (None, None) => return Ordering::Equal,
                        // Shorter prerelease list sorts first.
                        (None, Some(_)) => return Ordering::Less,
                        (Some(_), None) => return Ordering::Greater,
                        (Some(x), Some(y)) => {
                            let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
                                (Ok(xn), Ok(yn)) => xn.cmp(&yn),
                                // Numeric identifiers sort before alphanumeric.
                                (Ok(_), Err(_)) => Ordering::Less,
                                (Err(_), Ok(_)) => Ordering::Greater,
                                (Err(_), Err(_)) => x.cmp(y),
                            };
                            if ord != Ordering::Equal {
                                return ord;
                            }
                        }
                    }
                }
            }
        }
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

// ---------------------------------------------------------------------------
// Release channel
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Channel {
    #[default]
    Stable,
    Beta,
}

impl Channel {
    pub fn as_str(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Beta => "beta",
        }
    }

    pub fn parse(value: &str) -> Option<Channel> {
        match value.trim().to_ascii_lowercase().as_str() {
            "stable" | "stabil" => Some(Channel::Stable),
            "beta" => Some(Channel::Beta),
            _ => None,
        }
    }

    /// Beta subscribers also receive stable releases; stable
    /// subscribers never receive beta releases.
    pub fn accepts(self, manifest_channel: Channel) -> bool {
        match self {
            Channel::Stable => manifest_channel == Channel::Stable,
            Channel::Beta => true,
        }
    }
}

// ---------------------------------------------------------------------------
// Signed manifest model
// ---------------------------------------------------------------------------

/// Parsed `zylunara-update.toml`. Parsing never trusts the input:
/// every field is validated, and any problem rejects the whole
/// manifest (a malformed manifest means "no update", never a
/// best-effort offer).
#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    pub version: Version,
    pub channel: Channel,
    /// Target architecture, e.g. `"x64"`. Present from day one so
    /// a future ARM64 build never gets offered an x64 payload.
    pub arch: String,
    /// HTTPS download URL of the payload zip.
    pub url: String,
    /// Lowercase hex SHA-256 of the payload zip.
    pub sha256: String,
    pub size_bytes: Option<u64>,
    pub notes_id: String,
    pub notes_en: String,
    /// Builds older than this must update via the full installer
    /// (e.g. after a settings-format break), not the zip swap.
    pub min_supported: Option<Version>,
}

const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const MAX_NOTES_CHARS: usize = 4_000;

fn manifest_string(value: &str) -> Option<String> {
    let value = value.trim();
    let inner = value.strip_prefix('"').and_then(|v| v.strip_suffix('"'))?;
    // No escapes in this subset: notes are single-line plain text.
    if inner.contains('"') || inner.contains('\\') {
        return None;
    }
    Some(inner.to_string())
}

/// Parse and validate a manifest. `Err` carries every problem
/// found, for the update log; the caller treats any `Err` as
/// "no update available".
pub fn parse_manifest_toml(input: &str) -> Result<Manifest, Vec<String>> {
    if input.len() > MAX_MANIFEST_BYTES {
        return Err(vec!["manifest terlalu besar".to_string()]);
    }
    let mut version = None;
    let mut channel = None;
    let mut arch = None;
    let mut url = None;
    let mut sha256 = None;
    let mut size_bytes = None;
    let mut notes_id = String::new();
    let mut notes_en = String::new();
    let mut min_supported = None;
    let mut errors = Vec::new();

    for (index, raw_line) in input.lines().enumerate() {
        let line_no = index + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            errors.push(format!("baris {line_no}: bukan key = value"));
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "version" => match manifest_string(value).and_then(|v| Version::parse(&v)) {
                Some(v) => version = Some(v),
                None => errors.push(format!("baris {line_no}: version tidak valid")),
            },
            "channel" => match manifest_string(value).and_then(|v| Channel::parse(&v)) {
                Some(c) => channel = Some(c),
                None => errors.push(format!("baris {line_no}: channel tidak dikenal")),
            },
            "arch" => match manifest_string(value) {
                Some(a) if matches!(a.as_str(), "x64" | "arm64") => arch = Some(a),
                _ => errors.push(format!("baris {line_no}: arch tidak dikenal")),
            },
            "url" => match manifest_string(value) {
                // HTTPS only, no credentials, no whitespace: the
                // signature protects integrity, TLS protects the
                // fact that an update exists at all.
                Some(u)
                    if u.starts_with("https://")
                        && u.len() > "https://".len()
                        && !u.chars().any(|c| c.is_whitespace() || c == '@') =>
                {
                    url = Some(u)
                }
                _ => errors.push(format!("baris {line_no}: url harus https tanpa kredensial")),
            },
            "sha256" => match manifest_string(value) {
                Some(h)
                    if h.len() == 64
                        && h.bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) =>
                {
                    sha256 = Some(h)
                }
                _ => errors.push(format!("baris {line_no}: sha256 harus 64 hex huruf kecil")),
            },
            "size_bytes" => match value.parse::<u64>() {
                Ok(n) if n > 0 => size_bytes = Some(n),
                _ => errors.push(format!("baris {line_no}: size_bytes tidak valid")),
            },
            "notes_id" => match manifest_string(value) {
                Some(n) if n.chars().count() <= MAX_NOTES_CHARS => notes_id = n,
                _ => errors.push(format!("baris {line_no}: notes_id tidak valid")),
            },
            "notes_en" => match manifest_string(value) {
                Some(n) if n.chars().count() <= MAX_NOTES_CHARS => notes_en = n,
                _ => errors.push(format!("baris {line_no}: notes_en tidak valid")),
            },
            "min_supported" => match manifest_string(value).and_then(|v| Version::parse(&v)) {
                Some(v) => min_supported = Some(v),
                None => errors.push(format!("baris {line_no}: min_supported tidak valid")),
            },
            _ => errors.push(format!("baris {line_no}: kunci {key} tidak dikenal")),
        }
    }

    let (Some(version), Some(channel), Some(arch), Some(url), Some(sha256)) =
        (version, channel, arch, url, sha256)
    else {
        errors.push("manifest tidak lengkap (version/channel/arch/url/sha256 wajib)".to_string());
        return Err(errors);
    };
    if let Some(min) = &min_supported {
        if *min > version {
            errors.push("min_supported lebih baru dari version".to_string());
        }
    }
    if errors.is_empty() {
        Ok(Manifest {
            version,
            channel,
            arch,
            url,
            sha256,
            size_bytes,
            notes_id,
            notes_en,
            min_supported,
        })
    } else {
        Err(errors)
    }
}

// ---------------------------------------------------------------------------
// Update decision
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum UpdateDecision {
    /// Nothing newer for this channel/arch.
    UpToDate,
    /// Offer this update to the user (never auto-install).
    Offer { version: Version },
    /// Manifest is older than or equal to the running build.
    /// Downgrades are never offered, even if signed.
    RejectDowngrade,
    /// Manifest belongs to a channel the user did not subscribe to.
    RejectChannel,
    /// Payload architecture does not match this build.
    RejectArch,
    /// User explicitly skipped exactly this version.
    Skipped,
    /// Running build is below `min_supported`: the zip swap is
    /// not safe, send the user to the full installer instead.
    MustUseInstaller { version: Version },
}

/// Decide what a *signature-verified* manifest means for this
/// build. Signature verification happens before this is called;
/// `decide` assumes authenticity and owns only policy.
pub fn decide(
    current: &Version,
    manifest: &Manifest,
    subscribed: Channel,
    build_arch: &str,
    skipped: Option<&Version>,
) -> UpdateDecision {
    if manifest.arch != build_arch {
        return UpdateDecision::RejectArch;
    }
    if !subscribed.accepts(manifest.channel) {
        return UpdateDecision::RejectChannel;
    }
    if manifest.version <= *current {
        return UpdateDecision::RejectDowngrade;
    }
    if skipped == Some(&manifest.version) {
        return UpdateDecision::Skipped;
    }
    if let Some(min) = &manifest.min_supported {
        if current < min {
            return UpdateDecision::MustUseInstaller {
                version: manifest.version.clone(),
            };
        }
    }
    UpdateDecision::Offer {
        version: manifest.version.clone(),
    }
}

// ---------------------------------------------------------------------------
// Check scheduling + autostart crash-loop guard (injected clock)
// ---------------------------------------------------------------------------

/// Default interval between update checks: once a day.
pub const UPDATE_CHECK_INTERVAL_SECS: i64 = 24 * 60 * 60;

/// Is a check due? `last_check_unix == 0` means never checked.
/// Clock skew into the future counts as due (a wrong clock must
/// not suppress checks forever); the host additionally jitters.
pub fn check_due(last_check_unix: i64, now_unix: i64, interval_secs: i64) -> bool {
    if last_check_unix <= 0 {
        return true;
    }
    now_unix >= last_check_unix.saturating_add(interval_secs.max(0)) || now_unix < last_check_unix
}

/// Autostart crash-loop guard: if the shell died abnormally this
/// many times inside the window, stop autostarting and tell the
/// user on next manual launch instead of making sign-in miserable.
pub const CRASH_LOOP_LIMIT: usize = 3;
pub const CRASH_LOOP_WINDOW_SECS: i64 = 10 * 60;

/// Given past abnormal-exit timestamps (unix seconds), should an
/// `--autostart` launch proceed at `now_unix`?
pub fn autostart_allowed(abnormal_exits: &[i64], now_unix: i64) -> bool {
    let recent = abnormal_exits
        .iter()
        .filter(|&&t| t <= now_unix && now_unix - t <= CRASH_LOOP_WINDOW_SECS)
        .count();
    recent < CRASH_LOOP_LIMIT
}

/// Drop timestamps outside the crash-loop window (for persisting
/// the trimmed list).
pub fn prune_abnormal_exits(abnormal_exits: &[i64], now_unix: i64) -> Vec<i64> {
    abnormal_exits
        .iter()
        .copied()
        .filter(|&t| t <= now_unix && now_unix - t <= CRASH_LOOP_WINDOW_SECS)
        .collect()
}

// ---------------------------------------------------------------------------
// Update journal + recovery
// ---------------------------------------------------------------------------

/// Swap phases, written to `update\journal.toml` at each step so
/// a power loss mid-swap recovers deterministically.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalPhase {
    /// Payload downloaded + hash-verified, not yet staged.
    Downloaded,
    /// Payload extracted to staging, version-probed.
    Staged,
    /// Helper is swapping install dir <-> backup/staging.
    Swapping,
    /// New build relaunched; waiting for its health marker.
    AwaitingHealth,
    /// Health marker seen; backup/journal cleanup pending.
    Done,
    /// Rolled back to the previous build.
    RolledBack,
}

impl JournalPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            JournalPhase::Downloaded => "downloaded",
            JournalPhase::Staged => "staged",
            JournalPhase::Swapping => "swapping",
            JournalPhase::AwaitingHealth => "awaiting_health",
            JournalPhase::Done => "done",
            JournalPhase::RolledBack => "rolled_back",
        }
    }

    pub fn parse(value: &str) -> Option<JournalPhase> {
        match value.trim() {
            "downloaded" => Some(JournalPhase::Downloaded),
            "staged" => Some(JournalPhase::Staged),
            "swapping" => Some(JournalPhase::Swapping),
            "awaiting_health" => Some(JournalPhase::AwaitingHealth),
            "done" => Some(JournalPhase::Done),
            "rolled_back" => Some(JournalPhase::RolledBack),
            _ => None,
        }
    }

    /// Legal forward transitions. Anything else means the journal
    /// is corrupt or from a newer updater: stop and roll back.
    pub fn can_transition_to(self, next: JournalPhase) -> bool {
        use JournalPhase::*;
        matches!(
            (self, next),
            (Downloaded, Staged)
                | (Downloaded, RolledBack)
                | (Staged, Swapping)
                | (Staged, RolledBack)
                | (Swapping, AwaitingHealth)
                | (Swapping, RolledBack)
                | (AwaitingHealth, Done)
                | (AwaitingHealth, RolledBack)
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Journal {
    pub from: Version,
    pub to: Version,
    pub phase: JournalPhase,
}

impl Journal {
    pub fn to_toml(&self) -> String {
        format!(
            "# Jurnal pembaruan Zylunara — jangan diedit tangan.\n\
             from = \"{}\"\n\
             to = \"{}\"\n\
             phase = \"{}\"\n",
            self.from,
            self.to,
            self.phase.as_str()
        )
    }

    pub fn parse_toml(input: &str) -> Option<Journal> {
        let mut from = None;
        let mut to = None;
        let mut phase = None;
        for line in input.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, value) = line.split_once('=')?;
            let value = manifest_string(value)?;
            match key.trim() {
                "from" => from = Version::parse(&value),
                "to" => to = Version::parse(&value),
                "phase" => phase = JournalPhase::parse(&value),
                _ => return None,
            }
        }
        Some(Journal {
            from: from?,
            to: to?,
            phase: phase?,
        })
    }
}

/// What to do about a journal found at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// Nothing to recover; delete journal/staging leftovers.
    CleanUp,
    /// Swap was interrupted but staging is intact: finish it.
    ResumeSwap,
    /// Restore the backup build and relaunch it.
    RollBack,
    /// New build is up but health marker not yet written: wait
    /// (the helper/shell health check decides Done vs RollBack).
    AwaitHealth,
}

/// Recovery decision from journal phase + on-disk facts. The
/// bias is always toward the known-good previous build: any
/// doubt rolls back.
pub fn recovery_action(
    journal: &Journal,
    backup_exists: bool,
    staging_exists: bool,
    healthy_marker: bool,
) -> Recovery {
    use JournalPhase::*;
    match journal.phase {
        Downloaded | Done | RolledBack => Recovery::CleanUp,
        Staged => {
            if staging_exists {
                Recovery::ResumeSwap
            } else {
                Recovery::CleanUp
            }
        }
        Swapping => {
            if staging_exists && backup_exists {
                Recovery::ResumeSwap
            } else if backup_exists {
                Recovery::RollBack
            } else {
                Recovery::CleanUp
            }
        }
        AwaitingHealth => {
            if healthy_marker {
                Recovery::CleanUp
            } else if backup_exists {
                Recovery::AwaitHealth
            } else {
                Recovery::CleanUp
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Hex + constant-time compare (public data, but cheap to do right)
// ---------------------------------------------------------------------------

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn hex_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.trim().as_bytes();
    if bytes.len() % 2 != 0 {
        return None;
    }
    fn nibble(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        out.push((nibble(pair[0])? << 4) | nibble(pair[1])?);
    }
    Some(out)
}

/// Compare a computed payload hash against the manifest's hex
/// digest without early exit.
pub fn hash_matches(computed: &[u8; 32], expected_hex: &str) -> bool {
    let Some(expected) = hex_decode(expected_hex) else {
        return false;
    };
    if expected.len() != 32 {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= computed[i] ^ expected[i];
    }
    diff == 0
}

// ---------------------------------------------------------------------------
// SHA-256 (FIPS 180-4), verification-side only
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex_encode(&sha256(data))
}

// ---------------------------------------------------------------------------
// SHA-512 (FIPS 180-4), needed inside Ed25519 verification
// ---------------------------------------------------------------------------

const SHA512_K: [u64; 80] = [
    0x428a2f98d728ae22,
    0x7137449123ef65cd,
    0xb5c0fbcfec4d3b2f,
    0xe9b5dba58189dbbc,
    0x3956c25bf348b538,
    0x59f111f1b605d019,
    0x923f82a4af194f9b,
    0xab1c5ed5da6d8118,
    0xd807aa98a3030242,
    0x12835b0145706fbe,
    0x243185be4ee4b28c,
    0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f,
    0x80deb1fe3b1696b1,
    0x9bdc06a725c71235,
    0xc19bf174cf692694,
    0xe49b69c19ef14ad2,
    0xefbe4786384f25e3,
    0x0fc19dc68b8cd5b5,
    0x240ca1cc77ac9c65,
    0x2de92c6f592b0275,
    0x4a7484aa6ea6e483,
    0x5cb0a9dcbd41fbd4,
    0x76f988da831153b5,
    0x983e5152ee66dfab,
    0xa831c66d2db43210,
    0xb00327c898fb213f,
    0xbf597fc7beef0ee4,
    0xc6e00bf33da88fc2,
    0xd5a79147930aa725,
    0x06ca6351e003826f,
    0x142929670a0e6e70,
    0x27b70a8546d22ffc,
    0x2e1b21385c26c926,
    0x4d2c6dfc5ac42aed,
    0x53380d139d95b3df,
    0x650a73548baf63de,
    0x766a0abb3c77b2a8,
    0x81c2c92e47edaee6,
    0x92722c851482353b,
    0xa2bfe8a14cf10364,
    0xa81a664bbc423001,
    0xc24b8b70d0f89791,
    0xc76c51a30654be30,
    0xd192e819d6ef5218,
    0xd69906245565a910,
    0xf40e35855771202a,
    0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8,
    0x1e376c085141ab53,
    0x2748774cdf8eeb99,
    0x34b0bcb5e19b48a8,
    0x391c0cb3c5c95a63,
    0x4ed8aa4ae3418acb,
    0x5b9cca4f7763e373,
    0x682e6ff3d6b2b8a3,
    0x748f82ee5defb2fc,
    0x78a5636f43172f60,
    0x84c87814a1f0ab72,
    0x8cc702081a6439ec,
    0x90befffa23631e28,
    0xa4506cebde82bde9,
    0xbef9a3f7b2c67915,
    0xc67178f2e372532b,
    0xca273eceea26619c,
    0xd186b8c721c0c207,
    0xeada7dd6cde0eb1e,
    0xf57d4f7fee6ed178,
    0x06f067aa72176fba,
    0x0a637dc5a2c898a6,
    0x113f9804bef90dae,
    0x1b710b35131c471b,
    0x28db77f523047d84,
    0x32caab7b40c72493,
    0x3c9ebe0a15c9bebc,
    0x431d67c49c100d4c,
    0x4cc5d4becb3e42b6,
    0x597f299cfc657e2a,
    0x5fcb6fab3ad6faec,
    0x6c44198c4a475817,
];

pub fn sha512(data: &[u8]) -> [u8; 64] {
    let mut h: [u64; 8] = [
        0x6a09e667f3bcc908,
        0xbb67ae8584caa73b,
        0x3c6ef372fe94f82b,
        0xa54ff53a5f1d36f1,
        0x510e527fade682d1,
        0x9b05688c2b3e6c1f,
        0x1f83d9abfb41bd6b,
        0x5be0cd19137e2179,
    ];
    let bit_len = (data.len() as u128) * 8;
    let mut msg = Vec::with_capacity(data.len() + 144);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 128 != 112 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for block in msg.chunks_exact(128) {
        let mut w = [0u64; 80];
        for i in 0..16 {
            let mut buf = [0u8; 8];
            buf.copy_from_slice(&block[i * 8..i * 8 + 8]);
            w[i] = u64::from_be_bytes(buf);
        }
        for i in 16..80 {
            let s0 = w[i - 15].rotate_right(1) ^ w[i - 15].rotate_right(8) ^ (w[i - 15] >> 7);
            let s1 = w[i - 2].rotate_right(19) ^ w[i - 2].rotate_right(61) ^ (w[i - 2] >> 6);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..80 {
            let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA512_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 64];
    for (i, word) in h.iter().enumerate() {
        out[i * 8..i * 8 + 8].copy_from_slice(&word.to_be_bytes());
    }
    out
}

// ---------------------------------------------------------------------------
// Ed25519 verification (RFC 8032), public data only
// ---------------------------------------------------------------------------
//
// Field arithmetic mod p = 2^255 - 19 with 4x64-bit limbs and
// u128 schoolbook multiplication. Deliberately simple over fast:
// verification runs once per update check. Rejects non-canonical
// encodings, S >= L, and small-order public keys / R points, and
// checks the cofactorless equation [S]B = R + [H(R||A||M)]A with
// H reduced mod L (RFC 8032 §5.1.7 with the stricter S bound).

const P_LIMBS: [u64; 4] = [
    0xffff_ffff_ffff_ffed,
    0xffff_ffff_ffff_ffff,
    0xffff_ffff_ffff_ffff,
    0x7fff_ffff_ffff_ffff,
];

/// Group order L = 2^252 + 27742317777372353535851937790883648493.
const L_LIMBS: [u64; 4] = [
    0x5812_631a_5cf5_d3ed,
    0x14de_f9de_a2f7_9cd6,
    0x0000_0000_0000_0000,
    0x1000_0000_0000_0000,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fe([u64; 4]);

fn cmp_limbs(a: &[u64; 4], b: &[u64; 4]) -> Ordering {
    for i in (0..4).rev() {
        match a[i].cmp(&b[i]) {
            Ordering::Equal => continue,
            ord => return ord,
        }
    }
    Ordering::Equal
}

fn sub_limbs(a: &[u64; 4], b: &[u64; 4]) -> [u64; 4] {
    // Caller guarantees a >= b.
    let mut out = [0u64; 4];
    let mut borrow = 0u64;
    for i in 0..4 {
        let (v, b1) = a[i].overflowing_sub(b[i]);
        let (v, b2) = v.overflowing_sub(borrow);
        out[i] = v;
        borrow = u64::from(b1 || b2);
    }
    out
}

impl Fe {
    const ZERO: Fe = Fe([0, 0, 0, 0]);
    const ONE: Fe = Fe([1, 0, 0, 0]);

    fn from_u64(v: u64) -> Fe {
        Fe([v, 0, 0, 0])
    }

    fn is_zero(&self) -> bool {
        self.0 == [0, 0, 0, 0]
    }

    fn is_odd(&self) -> bool {
        self.0[0] & 1 == 1
    }

    fn add(&self, other: &Fe) -> Fe {
        let mut out = [0u64; 4];
        let mut carry = 0u128;
        for i in 0..4 {
            let v = self.0[i] as u128 + other.0[i] as u128 + carry;
            out[i] = v as u64;
            carry = v >> 64;
        }
        // Sum < 2p, so one conditional subtraction canonicalizes.
        if carry > 0 || cmp_limbs(&out, &P_LIMBS) != Ordering::Less {
            out = sub_limbs(&out, &P_LIMBS);
        }
        Fe(out)
    }

    fn sub(&self, other: &Fe) -> Fe {
        if cmp_limbs(&self.0, &other.0) == Ordering::Less {
            // self + p - other (self + p cannot overflow 4 limbs
            // because self < p and p's top limb is 0x7fff...).
            let mut sum = [0u64; 4];
            let mut carry = 0u128;
            for i in 0..4 {
                let v = self.0[i] as u128 + P_LIMBS[i] as u128 + carry;
                sum[i] = v as u64;
                carry = v >> 64;
            }
            Fe(sub_limbs(&sum, &other.0))
        } else {
            Fe(sub_limbs(&self.0, &other.0))
        }
    }

    fn neg(&self) -> Fe {
        if self.is_zero() {
            Fe::ZERO
        } else {
            Fe(sub_limbs(&P_LIMBS, &self.0))
        }
    }

    fn mul(&self, other: &Fe) -> Fe {
        let mut wide = [0u64; 8];
        for i in 0..4 {
            let mut carry = 0u128;
            for j in 0..4 {
                let v = self.0[i] as u128 * other.0[j] as u128 + wide[i + j] as u128 + carry;
                wide[i + j] = v as u64;
                carry = v >> 64;
            }
            wide[i + 4] = carry as u64;
        }
        // Reduce mod p: 2^256 ≡ 38 (mod p) because 2^255 ≡ 19.
        // Fold the high half down twice, then canonicalize.
        let mut acc = [0u64; 5];
        let mut carry = 0u128;
        for i in 0..4 {
            let v = wide[i] as u128 + wide[i + 4] as u128 * 38 + carry;
            acc[i] = v as u64;
            carry = v >> 64;
        }
        acc[4] = carry as u64;
        // acc[4] is small (< 38 + slack); fold it the same way.
        let mut out = [acc[0], acc[1], acc[2], acc[3]];
        let mut carry = acc[4] as u128 * 38;
        for limb in &mut out {
            let v = *limb as u128 + carry;
            *limb = v as u64;
            carry = v >> 64;
        }
        // Value is now < p + small multiple; subtract p while >= p.
        // The top limb can transiently reach 0x8000... when carry
        // escaped, which the loop also handles via cmp on limbs
        // plus the escaped carry folded once more.
        if carry > 0 {
            let mut c = carry * 38;
            for limb in &mut out {
                let v = *limb as u128 + c;
                *limb = v as u64;
                c = v >> 64;
            }
        }
        while cmp_limbs(&out, &P_LIMBS) != Ordering::Less {
            out = sub_limbs(&out, &P_LIMBS);
        }
        Fe(out)
    }

    fn sqr(&self) -> Fe {
        self.mul(self)
    }

    fn pow(&self, exp: &[u64; 4]) -> Fe {
        let mut result = Fe::ONE;
        for i in (0..256).rev() {
            result = result.sqr();
            if (exp[i / 64] >> (i % 64)) & 1 == 1 {
                result = result.mul(self);
            }
        }
        result
    }

    fn inv(&self) -> Fe {
        // p - 2
        self.pow(&[
            0xffff_ffff_ffff_ffeb,
            0xffff_ffff_ffff_ffff,
            0xffff_ffff_ffff_ffff,
            0x7fff_ffff_ffff_ffff,
        ])
    }

    fn from_bytes(bytes: &[u8; 32]) -> Option<Fe> {
        let mut limbs = [0u64; 4];
        for i in 0..4 {
            let mut buf = [0u8; 8];
            buf.copy_from_slice(&bytes[i * 8..i * 8 + 8]);
            limbs[i] = u64::from_le_bytes(buf);
        }
        limbs[3] &= 0x7fff_ffff_ffff_ffff;
        if cmp_limbs(&limbs, &P_LIMBS) == Ordering::Less {
            Some(Fe(limbs))
        } else {
            None // non-canonical encoding
        }
    }
}

/// Curve constant d = -121665/121666 mod p, computed (not pasted)
/// so there is no magic constant to mistype.
fn curve_d() -> Fe {
    Fe::from_u64(121665).neg().mul(&Fe::from_u64(121666).inv())
}

/// sqrt(-1) mod p = 2^((p-1)/4).
fn sqrt_m1() -> Fe {
    Fe::from_u64(2).pow(&[
        0xffff_ffff_ffff_fffb,
        0xffff_ffff_ffff_ffff,
        0xffff_ffff_ffff_ffff,
        0x1fff_ffff_ffff_ffff,
    ])
}

/// Extended twisted-Edwards point (a = -1): x = X/Z, y = Y/Z,
/// T = XY/Z.
#[derive(Debug, Clone, Copy)]
struct Point {
    x: Fe,
    y: Fe,
    z: Fe,
    t: Fe,
}

impl Point {
    fn identity() -> Point {
        Point {
            x: Fe::ZERO,
            y: Fe::ONE,
            z: Fe::ONE,
            t: Fe::ZERO,
        }
    }

    fn add(&self, other: &Point, d2: &Fe) -> Point {
        // Hisil et al. extended-coordinate addition, a = -1.
        let a = self.y.sub(&self.x).mul(&other.y.sub(&other.x));
        let b = self.y.add(&self.x).mul(&other.y.add(&other.x));
        let c = d2.mul(&self.t).mul(&other.t);
        let dd = self.z.mul(&other.z);
        let dd = dd.add(&dd);
        let e = b.sub(&a);
        let f = dd.sub(&c);
        let g = dd.add(&c);
        let h = b.add(&a);
        Point {
            x: e.mul(&f),
            y: g.mul(&h),
            t: e.mul(&h),
            z: f.mul(&g),
        }
    }

    fn double(&self) -> Point {
        let a = self.x.sqr();
        let b = self.y.sqr();
        let c = self.z.sqr();
        let c = c.add(&c);
        let d = a.neg();
        let e = self.x.add(&self.y).sqr().sub(&a).sub(&b);
        let g = d.add(&b);
        let f = g.sub(&c);
        let h = d.sub(&b);
        Point {
            x: e.mul(&f),
            y: g.mul(&h),
            t: e.mul(&h),
            z: f.mul(&g),
        }
    }

    fn scalar_mul(&self, scalar: &[u64; 4], d2: &Fe) -> Point {
        let mut result = Point::identity();
        for i in (0..256).rev() {
            result = result.double();
            if (scalar[i / 64] >> (i % 64)) & 1 == 1 {
                result = result.add(self, d2);
            }
        }
        result
    }

    fn equals(&self, other: &Point) -> bool {
        // Cross-multiply to avoid inverting Z.
        self.x.mul(&other.z) == other.x.mul(&self.z) && self.y.mul(&other.z) == other.y.mul(&self.z)
    }

    fn is_small_order(&self, d2: &Fe) -> bool {
        // [8]P == identity  <=>  P is in the small-order subgroup.
        let mut p = *self;
        for _ in 0..3 {
            p = p.double();
        }
        let _ = d2;
        p.equals(&Point::identity())
    }

    fn decompress(bytes: &[u8; 32]) -> Option<Point> {
        let x_sign = bytes[31] >> 7;
        let y = Fe::from_bytes(bytes)?;
        let d = curve_d();
        let y2 = y.sqr();
        // x^2 = (y^2 - 1) / (d*y^2 + 1)
        let num = y2.sub(&Fe::ONE);
        let den = d.mul(&y2).add(&Fe::ONE);
        if den.is_zero() {
            return None;
        }
        let x2 = num.mul(&den.inv());
        // x = x2^((p+3)/8), with sqrt(-1) correction.
        let mut x = x2.pow(&[
            0xffff_ffff_ffff_fffe,
            0xffff_ffff_ffff_ffff,
            0xffff_ffff_ffff_ffff,
            0x0fff_ffff_ffff_ffff,
        ]);
        if x.sqr() != x2 {
            x = x.mul(&sqrt_m1());
        }
        if x.sqr() != x2 {
            return None; // no square root: not a curve point
        }
        if x.is_zero() && x_sign == 1 {
            return None; // RFC 8032: x = 0 with sign bit set is invalid
        }
        if x.is_odd() != (x_sign == 1) {
            x = x.neg();
        }
        Some(Point {
            x,
            y,
            z: Fe::ONE,
            t: x.mul(&y),
        })
    }

    fn base() -> Option<Point> {
        // Compressed base point: 0x58 followed by 0x66 * 31.
        let mut bytes = [0x66u8; 32];
        bytes[0] = 0x58;
        Point::decompress(&bytes)
    }
}

fn limbs_from_bytes(bytes: &[u8]) -> [u64; 4] {
    let mut limbs = [0u64; 4];
    for i in 0..4 {
        let mut buf = [0u8; 8];
        buf.copy_from_slice(&bytes[i * 8..i * 8 + 8]);
        limbs[i] = u64::from_le_bytes(buf);
    }
    limbs
}

/// Reduce a 512-bit little-endian value mod L (bit-by-bit long
/// division; runs once per verification).
fn reduce_mod_l(bytes: &[u8; 64]) -> [u64; 4] {
    let mut rem = [0u64; 4];
    for i in (0..512).rev() {
        // rem = rem * 2 + next bit
        let mut carry = ((bytes[i / 8] >> (i % 8)) & 1) as u64;
        for limb in &mut rem {
            let next_carry = *limb >> 63;
            *limb = (*limb << 1) | carry;
            carry = next_carry;
        }
        if cmp_limbs(&rem, &L_LIMBS) != Ordering::Less {
            rem = sub_limbs(&rem, &L_LIMBS);
        }
    }
    rem
}

/// Verify an Ed25519 signature over `message` under `public_key`.
/// False on any malformed input; never panics.
pub fn ed25519_verify(public_key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
    let (r_bytes, s_bytes) = signature.split_at(32);
    let mut r_enc = [0u8; 32];
    r_enc.copy_from_slice(r_bytes);
    let s = limbs_from_bytes(s_bytes);
    if cmp_limbs(&s, &L_LIMBS) != Ordering::Less {
        return false; // S must be in [0, L)
    }
    let Some(a_point) = Point::decompress(public_key) else {
        return false;
    };
    let Some(r_point) = Point::decompress(&r_enc) else {
        return false;
    };
    let Some(base) = Point::base() else {
        return false;
    };
    let d2 = {
        let d = curve_d();
        d.add(&d)
    };
    if a_point.is_small_order(&d2) || r_point.is_small_order(&d2) {
        return false;
    }
    let mut hash_input = Vec::with_capacity(64 + message.len());
    hash_input.extend_from_slice(&r_enc);
    hash_input.extend_from_slice(public_key);
    hash_input.extend_from_slice(message);
    let k = reduce_mod_l(&sha512(&hash_input));
    let lhs = base.scalar_mul(&s, &d2);
    let rhs = r_point.add(&a_point.scalar_mul(&k, &d2), &d2);
    lhs.equals(&rhs)
}

/// Verify a detached manifest signature against the embedded
/// keys. With no keys embedded (this build) this is always
/// false: updates fail closed until Mason provisions the key.
pub fn verify_manifest_signature(manifest_bytes: &[u8], signature: &[u8]) -> bool {
    let Ok(sig) = <[u8; 64]>::try_from(signature) else {
        return false;
    };
    UPDATE_PUBKEYS
        .iter()
        .any(|key| ed25519_verify(key, manifest_bytes, &sig))
}

/// Verify a payload against the manifest digest.
pub fn verify_payload(manifest: &Manifest, payload: &[u8]) -> bool {
    if let Some(size) = manifest.size_bytes {
        if payload.len() as u64 != size {
            return false;
        }
    }
    hash_matches(&sha256(payload), &manifest.sha256)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        Version::parse(text).expect("valid version in test")
    }

    #[test]
    fn current_version_parses() {
        assert_eq!(Version::current().to_string(), CURRENT_VERSION);
    }

    #[test]
    fn version_parse_and_ordering() {
        assert!(v("0.8.0") < v("0.8.1"));
        assert!(v("0.9.0") < v("1.0.0"));
        assert!(v("1.0.0-alpha") < v("1.0.0-alpha.1"));
        assert!(v("1.0.0-alpha.1") < v("1.0.0-alpha.beta"));
        assert!(v("1.0.0-alpha.beta") < v("1.0.0-beta"));
        assert!(v("1.0.0-beta") < v("1.0.0-beta.2"));
        assert!(v("1.0.0-beta.2") < v("1.0.0-beta.11"));
        assert!(v("1.0.0-beta.11") < v("1.0.0-rc.1"));
        assert!(v("1.0.0-rc.1") < v("1.0.0"));
        assert_eq!(v("v1.2.3"), v("1.2.3"));
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "01.2.3",
            "1.2.x",
            "1.2.3+build",
            "1.2.3-",
            "1.2.3-alpha..1",
            "1.2.3-alpha.01",
            "-1.2.3",
            "99999999999999999999.0.0",
        ] {
            assert!(Version::parse(bad).is_none(), "{bad:?} must be rejected");
        }
    }

    fn manifest_text() -> String {
        format!(
            "version = \"0.9.0\"\n\
             channel = \"stable\"\n\
             arch = \"x64\"\n\
             url = \"https://example.invalid/zylunara-0.9.0-win64.zip\"\n\
             sha256 = \"{}\"\n\
             size_bytes = 1234567\n\
             notes_id = \"Perbaikan.\"\n\
             notes_en = \"Fixes.\"\n\
             min_supported = \"0.8.0\"\n",
            "a".repeat(64)
        )
    }

    #[test]
    fn manifest_parses_and_decides() {
        let manifest = parse_manifest_toml(&manifest_text()).expect("valid manifest");
        assert_eq!(manifest.version, v("0.9.0"));
        assert_eq!(
            decide(&v("0.8.0"), &manifest, Channel::Stable, "x64", None),
            UpdateDecision::Offer {
                version: v("0.9.0")
            }
        );
        // Downgrade / same version never offered.
        assert_eq!(
            decide(&v("0.9.0"), &manifest, Channel::Stable, "x64", None),
            UpdateDecision::RejectDowngrade
        );
        assert_eq!(
            decide(&v("1.0.0"), &manifest, Channel::Stable, "x64", None),
            UpdateDecision::RejectDowngrade
        );
        // Arch + channel + skip + min_supported.
        assert_eq!(
            decide(&v("0.8.0"), &manifest, Channel::Stable, "arm64", None),
            UpdateDecision::RejectArch
        );
        assert_eq!(
            decide(
                &v("0.8.0"),
                &manifest,
                Channel::Stable,
                "x64",
                Some(&v("0.9.0"))
            ),
            UpdateDecision::Skipped
        );
        assert_eq!(
            decide(&v("0.7.0"), &manifest, Channel::Stable, "x64", None),
            UpdateDecision::MustUseInstaller {
                version: v("0.9.0")
            }
        );
        // Beta subscriber accepts stable; stable rejects beta.
        assert!(Channel::Beta.accepts(Channel::Stable));
        assert!(!Channel::Stable.accepts(Channel::Beta));
    }

    #[test]
    fn manifest_rejects_garbage() {
        for bad in [
            "",
            "version = \"0.9.0\"\n",
            &manifest_text().replace("https://", "http://"),
            &manifest_text().replace(&"a".repeat(64), "xyz"),
            &manifest_text().replace("arch = \"x64\"", "arch = \"sparc\""),
            &manifest_text().replace("channel = \"stable\"", "channel = \"nightly\""),
            &format!("{}surprise = 1\n", manifest_text()),
            &manifest_text().replace("min_supported = \"0.8.0\"", "min_supported = \"9.9.9\""),
        ] {
            assert!(parse_manifest_toml(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn journal_round_trip_transitions_and_recovery() {
        let journal = Journal {
            from: v("0.8.0"),
            to: v("0.9.0"),
            phase: JournalPhase::Swapping,
        };
        assert_eq!(
            Journal::parse_toml(&journal.to_toml()),
            Some(journal.clone())
        );
        assert!(JournalPhase::Downloaded.can_transition_to(JournalPhase::Staged));
        assert!(JournalPhase::AwaitingHealth.can_transition_to(JournalPhase::Done));
        assert!(!JournalPhase::Downloaded.can_transition_to(JournalPhase::Done));
        assert!(!JournalPhase::Done.can_transition_to(JournalPhase::Swapping));
        assert_eq!(
            recovery_action(&journal, true, true, false),
            Recovery::ResumeSwap
        );
        assert_eq!(
            recovery_action(&journal, true, false, false),
            Recovery::RollBack
        );
        let awaiting = Journal {
            phase: JournalPhase::AwaitingHealth,
            ..journal.clone()
        };
        assert_eq!(
            recovery_action(&awaiting, true, false, false),
            Recovery::AwaitHealth
        );
        assert_eq!(
            recovery_action(&awaiting, true, false, true),
            Recovery::CleanUp
        );
        assert!(Journal::parse_toml("from = \"x\"\n").is_none());
    }

    #[test]
    fn schedule_and_crash_loop() {
        assert!(check_due(0, 1_000, UPDATE_CHECK_INTERVAL_SECS));
        assert!(!check_due(1_000, 1_000 + 60, UPDATE_CHECK_INTERVAL_SECS));
        assert!(check_due(
            1_000,
            1_000 + UPDATE_CHECK_INTERVAL_SECS,
            UPDATE_CHECK_INTERVAL_SECS
        ));
        assert!(check_due(2_000, 1_000, UPDATE_CHECK_INTERVAL_SECS)); // clock skew
        assert!(autostart_allowed(&[], 10_000));
        assert!(autostart_allowed(&[9_900, 9_950], 10_000));
        assert!(!autostart_allowed(&[9_900, 9_950, 9_990], 10_000));
        // Old failures fall out of the window.
        assert!(autostart_allowed(&[0, 10, 20], 100_000));
        assert_eq!(prune_abnormal_exits(&[0, 9_990], 10_000), vec![9_990]);
    }

    #[test]
    fn sha256_known_answers() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // One million 'a' (FIPS example): exercises many blocks.
        assert_eq!(
            sha256_hex(&vec![b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn sha512_known_answers() {
        assert_eq!(
            hex_encode(&sha512(b"abc")),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
        assert_eq!(
            hex_encode(&sha512(b"")),
            "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e"
        );
    }

    #[test]
    fn ed25519_rfc8032_vector_and_tampering() {
        // RFC 8032 TEST 1: empty message.
        let public_key: [u8; 32] =
            hex_decode("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
                .unwrap()
                .try_into()
                .unwrap();
        let signature: [u8; 64] = hex_decode(
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155\
             5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        )
        .unwrap()
        .try_into()
        .unwrap();
        assert!(ed25519_verify(&public_key, b"", &signature));
        assert!(!ed25519_verify(&public_key, b"x", &signature));
        let mut tampered = signature;
        tampered[10] ^= 1;
        assert!(!ed25519_verify(&public_key, b"", &tampered));
        let mut bad_key = public_key;
        bad_key[0] ^= 1;
        assert!(!ed25519_verify(&bad_key, b"", &signature));
        // S = L (out of range) and identity/small-order keys reject.
        let mut s_too_big = signature;
        s_too_big[32..].copy_from_slice(&[
            0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9,
            0xde, 0x14, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
        ]);
        assert!(!ed25519_verify(&public_key, b"", &s_too_big));
        let identity_key = {
            let mut k = [0u8; 32];
            k[0] = 1; // y = 1, x = 0: identity point
            k
        };
        assert!(!ed25519_verify(&identity_key, b"", &signature));
        assert!(!ed25519_verify(&[0xff; 32], b"", &signature));
    }

    #[test]
    fn manifest_signature_fails_closed_without_keys() {
        // No embedded keys in this build: nothing verifies, ever.
        assert!(UPDATE_PUBKEYS.is_empty());
        assert!(!verify_manifest_signature(b"anything", &[0u8; 64]));
        assert!(!verify_manifest_signature(b"anything", &[0u8; 63]));
    }

    #[test]
    fn payload_verification() {
        let payload = b"fake zip bytes";
        let mut manifest = parse_manifest_toml(&manifest_text()).unwrap();
        manifest.sha256 = sha256_hex(payload);
        manifest.size_bytes = Some(payload.len() as u64);
        assert!(verify_payload(&manifest, payload));
        assert!(!verify_payload(&manifest, b"other bytes!"));
        manifest.size_bytes = Some(999);
        assert!(!verify_payload(&manifest, payload));
    }
}

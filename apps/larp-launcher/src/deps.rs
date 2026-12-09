//! The third-party DLLs LumeGX needs, from their official sources, each checked against its
//! SHA-256 and its publisher's signature before it is put where `larp.exe` looks (what
//! `install-deps.ps1` did):
//!
//! - `bin\D3D12\`: `D3D12Core.dll`, `d3d12SDKLayers.dll`, Microsoft's DirectX 12 Agility SDK
//!   1.620.2 (the `Microsoft.Direct3D.D3D12` package on nuget.org);
//! - `bin\fsr\`: AMD FidelityFX SDK v2.4.0's loader, upscaler and frame generation (AMD's
//!   GitHub, `signedbin`);
//! - `bin\dlss\`: NVIDIA DLSS v310.9.16 (NVIDIA's GitHub), on a PC with an NVIDIA card;
//! - `bin\xess\`: Intel XeSS frame generation and XeLL from the XeSS SDK v3.0.2 (Intel's GitHub
//!   release; the whole package, 73 MB, of which two DLLs and Intel's license are kept), when asked.
//!
//! A file already in place with the right SHA-256 is kept; nothing half-written is left.

use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::update::Progress;

const AGILITY_URL: &str = "https://www.nuget.org/api/v2/package/Microsoft.Direct3D.D3D12/1.620.2";
const AGILITY_SHA: &str = "70489669C2BBEAF318B62D72B0AC3E753D521387BFC848C9763791C4E920BFCC";
const AGILITY_FILES: [(&str, &str); 2] = [
    ("D3D12Core.dll", "70A6D47D335B4A15180544C01A35B84474522A369DC582D85FE057313A3AEAA0"),
    ("d3d12SDKLayers.dll", "3140822F550003D322B0A0681E0C40AF7364C561296A1D7EEB96B3258C9CD32D"),
];
const FSR_BASE: &str = "https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/v2.4.0/Kits/FidelityFX/signedbin/";
const FSR_FILES: [(&str, &str); 3] = [
    ("amd_fidelityfx_loader_dx12.dll", "E2191D3C0828BE45EB8AFFD4E3EC0378F2293ADC345B772A7170EDCF3B021ECB"),
    ("amd_fidelityfx_upscaler_dx12.dll", "AAD4FCCCCB29084A655F9A4F9F613BD22C8C03FB4A0F8840148CC6543B4CCACE"),
    ("amd_fidelityfx_framegeneration_dx12.dll", "E6843252F58B0341A0D80F6A20BC0D840643EE95BC48C22CAC08745344577BB6"),
];
const DLSS_BASE: &str = "https://raw.githubusercontent.com/NVIDIA/DLSS/v310.9.16/lib/Windows_x86_64/rel/";
const DLSS_FILES: [(&str, &str); 2] = [
    ("nvngx_dlss.dll", "D00B5B0AB29C3CA101B70C3A5ECB3A01B7EF33766A3383A28A18623083E6123E"),
    ("nvngx_dlssg.dll", "8D59D49B36410DD6B62FEF2503A5871D347415BD85D943FA0848563A95DD50C7"),
];

const XESS_URL: &str = "https://github.com/intel/xess/releases/download/v3.0.2/XeSS_SDK_3.0.2.zip";
const XESS_SHA: &str = "88B8A373F30E33F3558A77A93E634F11B8132FC3047EA1A8EDEEAD32B8471990";
const XESS_FILES: [(&str, &str); 2] = [
    ("libxess_fg.dll", "EC5E0C65E075570C6EDE72618BB666D0BE0C2E10B2EA9762C0FE8CB8E375AB27"),
    ("libxell.dll", "D2030DCD694FDA8F2EC7E044B13E6DB8F0B56D4BA9113A5EFAD334E3F3DED8C7"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Set {
    Agility,
    Fsr,
    Dlss,
    Xess,
}

fn has_sha(path: &Path, sha: &str) -> bool {
    path.is_file() && larp_net::sha256_file(path).is_ok_and(|s| s == sha)
}

fn signed_by(path: &Path, who: &str) -> bool {
    larp_net::signer(path).is_ok_and(|s| s.contains(who))
}

/// `url` into `to`, checked against `sha`; nothing left at `to` otherwise.
fn save_checked(url: &str, to: &Path, sha: &str, say: &dyn Fn(String)) -> Result<()> {
    let name = to.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    larp_net::download(url, to, |done, total| {
        say(match total {
            Some(t) if t > 0 => format!("{name}: {} / {} MB", done >> 20, (t >> 20).max(1)),
            _ => format!("{name}: {} MB", done >> 20),
        })
    })
    .with_context(|| format!("download of {url}"))?;
    let got = larp_net::sha256_file(to)?;
    if got != sha {
        let _ = std::fs::remove_file(to);
        bail!("SHA-256 of {url} is {got}, not {sha}; not installed");
    }
    Ok(())
}

/// Installs `set` into `bin`; the lines of what was done.
pub fn install(bin: &Path, set: Set, progress: &Progress) -> Result<Vec<String>> {
    let say = |s: String| {
        if let Ok(mut p) = progress.lock() {
            *p = s;
        }
    };
    let mut done = Vec::new();
    let temp = std::env::temp_dir().join("larp-deps");
    std::fs::create_dir_all(&temp)?;
    match set {
        Set::Agility => {
            let dir = bin.join("D3D12");
            std::fs::create_dir_all(&dir)?;
            if AGILITY_FILES.iter().all(|(n, sha)| has_sha(&dir.join(n), sha)) {
                done.push(format!("Agility SDK: already in {}", dir.display()));
            } else {
                let pkg = temp.join("Microsoft.Direct3D.D3D12.1.620.2.nupkg");
                save_checked(AGILITY_URL, &pkg, AGILITY_SHA, &say)?;
                let x = temp.join("agility");
                let _ = std::fs::remove_dir_all(&x);
                let members: Vec<String> = AGILITY_FILES.iter().map(|(n, _)| format!("build/native/bin/x64/{n}")).collect();
                larp_net::unzip(&pkg, &x, &members)?;
                for (n, sha) in AGILITY_FILES {
                    let from = x.join("build").join("native").join("bin").join("x64").join(n);
                    if !from.is_file() {
                        bail!("{n} is not in the package");
                    }
                    let to = dir.join(n);
                    std::fs::copy(&from, &to)?;
                    if !has_sha(&to, sha) || !signed_by(&to, "Microsoft Corporation") {
                        let _ = std::fs::remove_file(&to);
                        bail!("{n} failed its SHA-256 or signature check");
                    }
                }
                let _ = std::fs::remove_dir_all(&x);
                let _ = std::fs::remove_file(&pkg);
                done.push(format!("Agility SDK: installed in {} (signed by Microsoft, SHA-256 checked)", dir.display()));
            }
        }
        Set::Xess => {
            let dir = bin.join("xess");
            std::fs::create_dir_all(&dir)?;
            if XESS_FILES.iter().all(|(n, sha)| has_sha(&dir.join(n), sha)) {
                done.push(format!("XeSS: already in {}", dir.display()));
            } else {
                let pkg = temp.join("XeSS_SDK_3.0.2.zip");
                save_checked(XESS_URL, &pkg, XESS_SHA, &say)?;
                let x = temp.join("xess");
                let _ = std::fs::remove_dir_all(&x);
                let mut members: Vec<String> = XESS_FILES.iter().map(|(n, _)| format!("bin/{n}")).collect();
                members.push("LICENSE.txt".to_owned());
                larp_net::unzip(&pkg, &x, &members)?;
                for (n, sha) in XESS_FILES {
                    let from = x.join("bin").join(n);
                    if !from.is_file() {
                        bail!("{n} is not in the package");
                    }
                    let to = dir.join(n);
                    std::fs::copy(&from, &to)?;
                    if !has_sha(&to, sha) || !signed_by(&to, "Intel Corporation") {
                        let _ = std::fs::remove_file(&to);
                        bail!("{n} failed its SHA-256 or signature check");
                    }
                }
                // Intel's terms go with its files (its license asks for them with a redistribution).
                let _ = std::fs::copy(x.join("LICENSE.txt"), dir.join("LICENSE.txt"));
                let _ = std::fs::remove_dir_all(&x);
                let _ = std::fs::remove_file(&pkg);
                done.push(format!("XeSS: installed in {} (signed by Intel, SHA-256 checked)", dir.display()));
            }
        }
        Set::Fsr | Set::Dlss => {
            let (sub, base, files, who, label) = match set {
                Set::Fsr => ("fsr", FSR_BASE, &FSR_FILES[..], "Advanced Micro Devices", "FSR"),
                _ => ("dlss", DLSS_BASE, &DLSS_FILES[..], "NVIDIA Corporation", "DLSS"),
            };
            let dir = bin.join(sub);
            std::fs::create_dir_all(&dir)?;
            for (n, sha) in files {
                let to = dir.join(n);
                if has_sha(&to, sha) {
                    done.push(format!("{label}: {n} already in place"));
                    continue;
                }
                save_checked(&format!("{base}{n}"), &to, sha, &say)?;
                if !signed_by(&to, who) {
                    let _ = std::fs::remove_file(&to);
                    bail!("{n} is not signed by {who}");
                }
                done.push(format!("{label}: {n} installed (signed, SHA-256 checked)"));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&temp);
    Ok(done)
}

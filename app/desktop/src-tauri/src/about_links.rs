//! Fixed About destinations. The engine-served page cannot choose an OS URL.

use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum AboutDestination {
    Site,
    Github,
    ReleaseNotes,
    PremiumLicence,
    FfmpegLicence,
    VcRuntimeLicence,
    RvmLicence,
    MmsFaLicence,
    CcByLicence,
    MitLicence,
    ApacheLicence,
    BsdTwoLicence,
    BsdThreeLicence,
    PythonLicence,
    TorchLicence,
    DetectorLicence,
    DanishLicence,
    CroatianLicence,
    HebrewLicence,
    HindiLicence,
    MplLicence,
    PillowLicence,
    LgplLicence,
}

/// Proposed upstream licence URL for the optional MatAnyone2 premium model
/// (repo `pq-yang/MatAnyone2`, S-Lab License 1.0).
pub(super) const PREMIUM_LICENCE_URL: &str =
    "https://github.com/pq-yang/MatAnyone2/blob/main/LICENSE.txt";

/// Fixed GNU GPL version 3 licence URL for the optional FFmpeg download.
pub(super) const FFMPEG_LICENCE_URL: &str = "https://www.gnu.org/licenses/gpl-3.0.html";

/// Microsoft's fixed Visual C++ Redistributable licence destination.
pub(super) const VC_RUNTIME_LICENCE_URL: &str = "https://aka.ms/VCRedistLicense";

/// Upstream licence for the standard RobustVideoMatting integration.
pub(super) const RVM_LICENCE_URL: &str =
    "https://github.com/PeterL1n/RobustVideoMatting/blob/master/LICENSE";

/// Fixed CC BY-NC 4.0 licence for the MMS forced aligner.
pub(super) const MMS_FA_LICENCE_URL: &str = "https://creativecommons.org/licenses/by-nc/4.0/";

fn valid_release_version(version: &str) -> bool {
    version.len() <= 32
        && version.split('.').count() == 3
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

pub(super) fn destination_url(
    destination: AboutDestination,
    version: Option<&str>,
) -> Result<String, String> {
    const REPO: &str = "https://github.com/martinsbrezauckis/shellx-cut";
    match destination {
        AboutDestination::Site if version.is_none() => Ok("https://theshellx.com/".into()),
        AboutDestination::Github if version.is_none() => Ok(REPO.into()),
        AboutDestination::PremiumLicence if version.is_none() => Ok(PREMIUM_LICENCE_URL.into()),
        AboutDestination::FfmpegLicence if version.is_none() => Ok(FFMPEG_LICENCE_URL.into()),
        AboutDestination::VcRuntimeLicence if version.is_none() => {
            Ok(VC_RUNTIME_LICENCE_URL.into())
        }
        AboutDestination::RvmLicence if version.is_none() => Ok(RVM_LICENCE_URL.into()),
        AboutDestination::MmsFaLicence if version.is_none() => Ok(MMS_FA_LICENCE_URL.into()),
        AboutDestination::CcByLicence if version.is_none() => {
            Ok("https://creativecommons.org/licenses/by/4.0/".into())
        }
        AboutDestination::MitLicence if version.is_none() => {
            Ok("https://opensource.org/license/mit".into())
        }
        AboutDestination::ApacheLicence if version.is_none() => {
            Ok("https://www.apache.org/licenses/LICENSE-2.0".into())
        }
        AboutDestination::BsdTwoLicence if version.is_none() => {
            Ok("https://opensource.org/license/bsd-2-clause".into())
        }
        AboutDestination::BsdThreeLicence if version.is_none() => {
            Ok("https://opensource.org/license/bsd-3-clause".into())
        }
        AboutDestination::PythonLicence if version.is_none() => {
            Ok("https://docs.python.org/3.12/license.html".into())
        }
        AboutDestination::TorchLicence if version.is_none() => {
            Ok("https://github.com/pytorch/pytorch/blob/main/LICENSE".into())
        }
        AboutDestination::DetectorLicence if version.is_none() => {
            Ok("https://github.com/pytorch/vision#pre-trained-model-license".into())
        }
        AboutDestination::DanishLicence if version.is_none() => {
            Ok("https://huggingface.co/saattrupdan/wav2vec2-xls-r-300m-ftspeech#license".into())
        }
        AboutDestination::CroatianLicence if version.is_none() => {
            Ok("https://huggingface.co/classla/wav2vec2-xls-r-parlaspeech-hr".into())
        }
        AboutDestination::HebrewLicence if version.is_none() => {
            Ok("https://huggingface.co/imvladikon/wav2vec2-xls-r-300m-hebrew".into())
        }
        AboutDestination::HindiLicence if version.is_none() => {
            Ok("https://huggingface.co/theainerd/Wav2Vec2-large-xlsr-hindi".into())
        }
        AboutDestination::MplLicence if version.is_none() => {
            Ok("https://www.mozilla.org/en-US/MPL/2.0/".into())
        }
        AboutDestination::PillowLicence if version.is_none() => {
            Ok("https://github.com/python-pillow/Pillow/blob/main/LICENSE".into())
        }
        AboutDestination::LgplLicence if version.is_none() => {
            Ok("https://www.gnu.org/licenses/lgpl-3.0.html".into())
        }
        AboutDestination::ReleaseNotes => match version {
            Some(version) if valid_release_version(version) => {
                Ok(format!("{REPO}/releases/tag/v{version}"))
            }
            Some(_) => Err(
                "The offered release version is invalid; open the latest release notes instead."
                    .into(),
            ),
            None => Ok(format!("{REPO}/releases/latest")),
        },
        _ => Err("A release version is only allowed for release notes.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destinations_are_fixed_and_versions_cannot_change_the_url_boundary() {
        assert_eq!(
            destination_url(AboutDestination::Site, None).unwrap(),
            "https://theshellx.com/"
        );
        assert_eq!(
            destination_url(AboutDestination::Github, None).unwrap(),
            "https://github.com/martinsbrezauckis/shellx-cut"
        );
        assert_eq!(
            destination_url(AboutDestination::PremiumLicence, None).unwrap(),
            PREMIUM_LICENCE_URL
        );
        assert_eq!(
            destination_url(AboutDestination::FfmpegLicence, None).unwrap(),
            FFMPEG_LICENCE_URL
        );
        assert_eq!(
            destination_url(AboutDestination::VcRuntimeLicence, None).unwrap(),
            VC_RUNTIME_LICENCE_URL
        );
        assert_eq!(
            destination_url(AboutDestination::RvmLicence, None).unwrap(),
            RVM_LICENCE_URL
        );
        assert_eq!(
            destination_url(AboutDestination::ReleaseNotes, None).unwrap(),
            "https://github.com/martinsbrezauckis/shellx-cut/releases/latest"
        );
        assert_eq!(
            destination_url(AboutDestination::ReleaseNotes, Some("0.6.115")).unwrap(),
            "https://github.com/martinsbrezauckis/shellx-cut/releases/tag/v0.6.115"
        );
        for version in [
            "",
            "v0.6.115",
            "0.6",
            "0.6.115/../../other",
            "0.6.115?x=1",
            "0.6.115#x",
            "0.6.115@evil",
            "0.6.115%2Fother",
            "0.6.115-rc.1",
            "1.2.3.4",
            "999999999999999999999999999999999",
        ] {
            assert!(
                destination_url(AboutDestination::ReleaseNotes, Some(version)).is_err(),
                "must refuse {version:?}"
            );
        }
        assert!(destination_url(AboutDestination::Site, Some("0.6.115")).is_err());
        assert!(destination_url(AboutDestination::Github, Some("0.6.115")).is_err());
        assert!(destination_url(AboutDestination::PremiumLicence, Some("0.6.115")).is_err());
        assert!(destination_url(AboutDestination::FfmpegLicence, Some("0.6.115")).is_err());
        assert!(destination_url(AboutDestination::VcRuntimeLicence, Some("0.6.115")).is_err());
        assert!(destination_url(AboutDestination::RvmLicence, Some("0.6.115")).is_err());
        assert!(destination_url(AboutDestination::MmsFaLicence, Some("0.6.115")).is_err());
        for (name, expected) in [
            ("vc_runtime_licence", VC_RUNTIME_LICENCE_URL),
            ("rvm_licence", RVM_LICENCE_URL),
            ("mms_fa_licence", MMS_FA_LICENCE_URL),
            (
                "cc_by_licence",
                "https://creativecommons.org/licenses/by/4.0/",
            ),
            ("mit_licence", "https://opensource.org/license/mit"),
            (
                "apache_licence",
                "https://www.apache.org/licenses/LICENSE-2.0",
            ),
            (
                "bsd_two_licence",
                "https://opensource.org/license/bsd-2-clause",
            ),
            (
                "bsd_three_licence",
                "https://opensource.org/license/bsd-3-clause",
            ),
            (
                "python_licence",
                "https://docs.python.org/3.12/license.html",
            ),
            (
                "torch_licence",
                "https://github.com/pytorch/pytorch/blob/main/LICENSE",
            ),
            (
                "detector_licence",
                "https://github.com/pytorch/vision#pre-trained-model-license",
            ),
            (
                "danish_licence",
                "https://huggingface.co/saattrupdan/wav2vec2-xls-r-300m-ftspeech#license",
            ),
            (
                "croatian_licence",
                "https://huggingface.co/classla/wav2vec2-xls-r-parlaspeech-hr",
            ),
            (
                "hebrew_licence",
                "https://huggingface.co/imvladikon/wav2vec2-xls-r-300m-hebrew",
            ),
            (
                "hindi_licence",
                "https://huggingface.co/theainerd/Wav2Vec2-large-xlsr-hindi",
            ),
            ("mpl_licence", "https://www.mozilla.org/en-US/MPL/2.0/"),
            (
                "pillow_licence",
                "https://github.com/python-pillow/Pillow/blob/main/LICENSE",
            ),
            ("lgpl_licence", "https://www.gnu.org/licenses/lgpl-3.0.html"),
        ] {
            let parse = || serde_json::from_value::<AboutDestination>(name.into()).unwrap();
            assert_eq!(destination_url(parse(), None).unwrap(), expected);
            assert!(destination_url(parse(), Some("0.6.115")).is_err());
        }
        assert!(serde_json::from_str::<AboutDestination>("\"other\"").is_err());
    }
}

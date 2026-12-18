//! The colour facts of SDR video: BT.709, limited range.
//!
//! FFmpeg reads a file that names no matrix as BT.601, and converts RGB to YUV
//! with BT.601 unless told otherwise. A Windows screen capture holds BT.709
//! limited-range samples, so every step that left the matrix unstated shifted
//! its colours. The rules here: a file Cut writes names all four facts; a step
//! that converts between RGB and YUV names its matrix; a file that names
//! nothing is read as stated by [`ColorFacts::capture_matrix`] (a screen
//! capture) or [`unnamed_matrix_for_size`] (anything imported).
//!
//! SECURITY: probe strings come from the media file. They are only compared
//! with constants; nothing from a probe reaches a filter graph.

use serde_json::Value;

/// Encoder options naming SDR BT.709 limited range in the written file. The
/// frames must already be BT.709: on frames that name nothing, FFmpeg would
/// take them for BT.601 and convert them.
pub const SDR_BT709_ARGS: [&str; 8] = [
    "-color_range",
    "tv",
    "-colorspace",
    "bt709",
    "-color_primaries",
    "bt709",
    "-color_trc",
    "bt709",
];

/// Filter naming frames that already are BT.709 limited-range YUV.
pub const NAME_SDR_BT709: &str =
    "setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv";

/// Scaler flags every matrix or range conversion must carry. FFmpeg 8.0.1's
/// default path from one YUV matrix to another corrupts isolated pixels (errors
/// above 100 levels along slice edges); with these flags the result is exact.
pub const EXACT_SCALE: &str = "flags=bicubic+accurate_rnd+full_chroma_int";

/// Filter that turns the incoming picture (RGB, or YUV naming its matrix) into
/// BT.709 limited-range YUV and says so on the frames.
pub const TO_SDR_BT709: &str = "scale=out_color_matrix=bt709:out_range=tv:\
     flags=bicubic+accurate_rnd+full_chroma_int,setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv";

/// Scale option for a JPEG output. JPEG has no matrix field: every reader takes
/// full-range BT.601, so BT.709 video must be converted, not copied across.
pub const JPEG_MATRIX: &str =
    "out_color_matrix=bt601:out_range=pc:flags=bicubic+accurate_rnd+full_chroma_int";

/// The matrix of imported YUV video that names none: BT.709 from HD up, BT.601
/// below. This follows what the editor's preview was measured to show (Edge reads
/// a 598-line file as BT.601 and a 1080-line one as BT.709), so an export does
/// not change what its author saw.
pub fn unnamed_matrix_for_size(width: u64, height: u64) -> Matrix {
    if width >= 1280 || height >= 720 {
        Matrix::Bt709
    } else {
        Matrix::Bt601
    }
}

/// Color metadata for the editing proxy, before its resize changes the
/// decoder's size-based matrix guess. Match the render's source_prep defaults
/// for BT.601 too. Leave full-range conversions and non-SDR formats alone.
/// Like the HDR proxy filter, a nonempty chain includes its leading comma.
pub fn proxy_sdr_tags(probe: &Value) -> String {
    if probe["kind"] != "video" {
        return String::new();
    }
    let Some(stream) = probe["raw"]["streams"]
        .as_array()
        .and_then(|streams| streams.iter().find(|s| s["codec_type"] == "video"))
    else {
        return String::new();
    };
    // The proxy maps 0:v:0. Never use another stream's facts for it.
    let facts = ColorFacts::from_stream(stream);
    if stream["disposition"]["attached_pic"] == 1
        || facts.width == 0
        || facts.height == 0
        || facts.is_full_range()
        || !matches!(
            facts.matrix.as_deref(),
            None | Some("bt709" | "bt470bg" | "smpte170m")
        )
    {
        return String::new();
    }
    let matrix = unnamed_matrix_for_size(facts.width, facts.height);
    facts
        .declaration_for(matrix, true)
        .map(|tags| format!(",{tags}"))
        .unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Matrix {
    Bt601,
    Bt709,
    Bt2020,
}

impl Matrix {
    /// The spelling `scale`'s `in_color_matrix` accepts.
    pub fn scale_name(self) -> &'static str {
        match self {
            Matrix::Bt601 => "bt601",
            Matrix::Bt709 => "bt709",
            Matrix::Bt2020 => "bt2020",
        }
    }
}

/// What a video stream names about its colours; `None` is "not named".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColorFacts {
    pub pix_fmt: Option<String>,
    pub matrix: Option<String>,
    pub primaries: Option<String>,
    pub transfer: Option<String>,
    pub range: Option<String>,
    /// Picture size; zero when not probed.
    pub width: u64,
    pub height: u64,
    /// The system that made the capture (`"windows"`, `"macos"`, `"linux"`),
    /// when it is known; only an untagged capture is read by it. `None` means
    /// the host's own policy.
    pub capture_platform: Option<String>,
}

/// The name [`ColorFacts::capture_platform`] holds for captures made here.
pub fn host_capture_platform() -> &'static str {
    if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "windows"
    }
}

/// The `-show_entries` stream fields [`ColorFacts::from_stream`] reads.
pub const PROBE_FIELDS: &str =
    "width,height,pix_fmt,color_range,color_space,color_transfer,color_primaries";

impl ColorFacts {
    /// From one ffprobe JSON stream object.
    pub fn from_stream(stream: &Value) -> Self {
        let named = |key: &str| {
            stream[key]
                .as_str()
                .filter(|v| !matches!(*v, "" | "unknown" | "unspecified" | "reserved"))
                .map(String::from)
        };
        Self {
            pix_fmt: named("pix_fmt"),
            matrix: named("color_space"),
            primaries: named("color_primaries"),
            transfer: named("color_transfer"),
            range: named("color_range"),
            width: stream["width"].as_u64().unwrap_or(0),
            height: stream["height"].as_u64().unwrap_or(0),
            capture_platform: None,
        }
    }

    /// From the whole `-of json` output of an ffprobe of one video stream.
    pub fn from_probe_json(bytes: &[u8]) -> Self {
        serde_json::from_slice::<Value>(bytes)
            .map(|probe| Self::from_stream(&probe["streams"][0]))
            .unwrap_or_default()
    }

    /// The matrix of a screen capture file that names none. On Linux the only
    /// screen route that wrote such a file converted with FFmpeg's BT.601
    /// default. The Windows hardware encoder was measured to hold BT.601 up to
    /// 720x576 and BT.709 for anything wider or taller (720x576, 716x638 and
    /// 1016x478 takes). macOS is taken as BT.709. A capture that names the
    /// system that made it is read by that system's rule, else by this host's.
    pub fn capture_matrix(&self) -> Matrix {
        let platform = match self.capture_platform.as_deref() {
            Some(known @ ("linux" | "macos" | "windows")) => known,
            _ => host_capture_platform(),
        };
        if platform == "linux" {
            Matrix::Bt601
        } else if platform == "macos" || self.width > 720 || self.height > 576 {
            Matrix::Bt709
        } else {
            Matrix::Bt601
        }
    }

    fn is_yuv(&self) -> bool {
        self.pix_fmt.as_deref().is_some_and(|format| {
            ["yuv", "yuyv", "uyvy", "nv", "p0"]
                .iter()
                .any(|prefix| format.starts_with(prefix))
        })
    }

    fn is_hdr(&self) -> bool {
        matches!(self.transfer.as_deref(), Some("smpte2084" | "arib-std-b67"))
    }

    fn is_full_range(&self) -> bool {
        self.range.as_deref() == Some("pc")
            || (self.range.is_none()
                && self
                    .pix_fmt
                    .as_deref()
                    .is_some_and(|format| format.starts_with("yuvj")))
    }

    /// The matrix this picture is read with: the named one, else `unnamed`.
    pub fn matrix_or(&self, unnamed: Matrix) -> Matrix {
        match self.matrix.as_deref() {
            Some("bt709") => Matrix::Bt709,
            Some("smpte170m" | "bt470bg") => Matrix::Bt601,
            Some("bt2020nc" | "bt2020c") => Matrix::Bt2020,
            _ => unnamed,
        }
    }

    /// `scale` options stating how to read this picture into RGB (leading
    /// colon-free list), or "" for a picture that is not YUV.
    pub fn rgb_input_options(&self, unnamed: Matrix) -> String {
        if !self.is_yuv() {
            return String::new();
        }
        format!(
            "in_color_matrix={}:in_range={}",
            self.matrix_or(unnamed).scale_name(),
            if self.is_full_range() { "pc" } else { "tv" }
        )
    }

    /// `setparams` naming what an unnamed YUV picture is, so that no later
    /// step reads it by FFmpeg's default. `None` when nothing is missing, the
    /// picture is not YUV, or it is HDR. Named facts are never overwritten.
    pub fn declaration(&self, unnamed: Matrix) -> Option<String> {
        self.declaration_for(unnamed, false)
    }

    fn declaration_for(&self, unnamed: Matrix, proxy: bool) -> Option<String> {
        if !self.is_yuv() || self.is_hdr() {
            return None;
        }
        let mut set = Vec::new();
        if self.matrix.is_none() {
            set.push(match unnamed {
                Matrix::Bt601 => "colorspace=smpte170m",
                Matrix::Bt709 => "colorspace=bt709",
                Matrix::Bt2020 => "colorspace=bt2020nc",
            });
        }
        // Render handles BT.601 in source_prep. Proxies keep the matrix,
        // but need the same defaults when primaries or transfer are absent.
        if proxy || self.matrix.as_deref().is_none_or(|m| m == "bt709") {
            if self.primaries.is_none() {
                set.push("color_primaries=bt709");
            }
            if self.transfer.is_none() {
                set.push("color_trc=bt709");
            }
        }
        if self.range.is_none() {
            set.push(if self.is_full_range() {
                "range=pc"
            } else {
                "range=tv"
            });
        }
        (!set.is_empty()).then(|| format!("setparams={}", set.join(":")))
    }

    /// Chain for a clip entering a BT.709 graph: name what is missing, and
    /// convert a BT.601 or BT.2020 picture there, so that no filter further on
    /// converts it with default scaler flags. `None` leaves the clip as it is.
    pub fn into_sdr_bt709(&self, unnamed: Matrix) -> Option<String> {
        let declare = self.declaration(unnamed);
        if !self.is_yuv() || self.is_hdr() || self.matrix_or(unnamed) == Matrix::Bt709 {
            return declare;
        }
        Some(match declare {
            Some(declare) => format!("{declare},{TO_SDR_BT709}"),
            None => TO_SDR_BT709.to_string(),
        })
    }

    /// Filter chain that turns this screen picture into declared SDR BT.709
    /// limited range, whatever it was; `None` leaves an HDR picture alone.
    pub fn capture_to_sdr_bt709(&self) -> Option<String> {
        if self.is_hdr() {
            return None;
        }
        Some(match self.declaration(self.capture_matrix()) {
            Some(declare) => format!("{declare},{TO_SDR_BT709}"),
            None => TO_SDR_BT709.to_string(),
        })
    }
}

import { Disclosure } from '../ds/containers'
import { LicenceLink, ToolLicencePointer } from './ToolLicencePointer'

/** Direct tools from perception_setup.rs. Optional packages vary by device and setup tier. */
function RuntimeLicences({ premium = false }: { premium?: boolean }) {
  return (
    <>
      <div>Installer (uv) — <LicenceLink to="mit_licence" /> or <LicenceLink to="apache_licence" />. Python — <LicenceLink to="python_licence" />.</div>
      <div>PyTorch — <LicenceLink to="torch_licence" />. TorchVision and NumPy — <LicenceLink to="bsd_three_licence" />.</div>
      {premium ? (
        <>
          <div>OpenCV, Kornia, Safetensors, Hugging Face Hub and Requests — <LicenceLink to="apache_licence" />.</div>
          <div>Hydra, einops, filelock, setuptools and gdown — <LicenceLink to="mit_licence" />.</div>
          <div>ImageIO and imageio-ffmpeg — <LicenceLink to="bsd_two_licence" />. OmegaConf, PyAV, SciPy and GitPython — <LicenceLink to="bsd_three_licence" />.</div>
          <div>Pillow — <LicenceLink to="pillow_licence" />. tqdm — <LicenceLink to="mpl_licence" /> and <LicenceLink to="mit_licence" />. EasyDict — <LicenceLink to="lgpl_licence" />.</div>
        </>
      ) : (
        <>
          <div>ONNX ASR, ONNX Runtime, faster-whisper, Silero VAD, Supervision, filelock and setuptools — <LicenceLink to="mit_licence" />.</div>
          <div>WhisperX and TorchAudio — <LicenceLink to="bsd_two_licence" />. SoundFile and PySceneDetect — <LicenceLink to="bsd_three_licence" />.</div>
          <div>Text detection (RapidOCR and PP-OCR), MediaPipe, OpenCV, Transformers and SentencePiece — <LicenceLink to="apache_licence" />.</div>
          <div>Subject detection may download SSDlite or Faster R-CNN weights. Check TorchVision’s <LicenceLink to="detector_licence" /> before use.</div>
        </>
      )}
    </>
  )
}

export function PremiumDownloadLicences({ className }: { className?: string }) {
  return (
    <div className={className} data-cut-tool-licence="sam2">
      Subject picker (SAM 2) — <LicenceLink to="apache_licence" />.
      <Disclosure title="Setup tool licenses" variant="details" data-cut-premium-tool-licenses>
        <RuntimeLicences premium />
      </Disclosure>
    </div>
  )
}

/** Language detection can select a different aligner. Show restrictions even before the language is known. */
export function CaptionDownloadLicences({ className, settings = false }: { className: string; settings?: boolean }) {
  return (
    <div className={className} data-cut-caption-licenses>
      <ToolLicencePointer kind="mms_fa" description={settings ? 'Word timing for smaller European languages has a separate license:' : undefined} />
      <div data-cut-tool-licence="speech">
        Fast captions and Smaller European languages — <LicenceLink to="cc_by_licence" />. Broad language coverage — <LicenceLink to="mit_licence" />.
      </div>
      <div data-cut-tool-licence="whisper_timing">
        Whisper word timing in French, German, Italian, Spanish and Vietnamese — <LicenceLink to="mms_fa_licence" /> (non-commercial use).
      </div>
      <Disclosure title="Word timing and setup tool licenses" variant="details" wrapTitle data-cut-caption-tool-licenses>
        <div>Whisper word timing in English — <LicenceLink to="mit_licence" />. Turkish — <LicenceLink to="cc_by_licence" />. Danish — <LicenceLink to="danish_licence" />.</div>
        <div>No license is listed for <LicenceLink to="croatian_licence" />, <LicenceLink to="hebrew_licence" /> or <LicenceLink to="hindi_licence" /> timing. Check with the model owner before use.</div>
        <div>Other supported Whisper timing models — <LicenceLink to="apache_licence" />.</div>
        <RuntimeLicences />
      </Disclosure>
    </div>
  )
}

export function TranslationLicenceNote() {
  return (
    <div className="insp__hint" data-cut-tool-licence="opus_mt">
      Local translation may download an Opus-MT model. The language pair determines the license (<LicenceLink to="apache_licence" /> or <LicenceLink to="cc_by_licence" />).
    </div>
  )
}

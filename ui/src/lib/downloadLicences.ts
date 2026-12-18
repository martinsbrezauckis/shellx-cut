// These keys, never page-supplied URLs, cross the desktop bridge. Keep in sync
// with about_links.rs. The browser uses the same fixed destinations directly.
export const downloadLicences = {
  cc_by_licence: { name: 'CC BY 4.0', url: 'https://creativecommons.org/licenses/by/4.0/' },
  mit_licence: { name: 'MIT', url: 'https://opensource.org/license/mit' },
  apache_licence: { name: 'Apache 2.0', url: 'https://www.apache.org/licenses/LICENSE-2.0' },
  bsd_two_licence: { name: 'BSD 2-Clause', url: 'https://opensource.org/license/bsd-2-clause' },
  bsd_three_licence: { name: 'BSD 3-Clause', url: 'https://opensource.org/license/bsd-3-clause' },
  python_licence: { name: 'PSF 2.0', url: 'https://docs.python.org/3.12/license.html' },
  torch_licence: { name: 'PyTorch license', url: 'https://github.com/pytorch/pytorch/blob/main/LICENSE' },
  detector_licence: { name: 'pretrained model terms', url: 'https://github.com/pytorch/vision#pre-trained-model-license' },
  danish_licence: { name: 'Danish Parliament terms', url: 'https://huggingface.co/saattrupdan/wav2vec2-xls-r-300m-ftspeech#license' },
  croatian_licence: { name: 'Croatian', url: 'https://huggingface.co/classla/wav2vec2-xls-r-parlaspeech-hr' },
  hebrew_licence: { name: 'Hebrew', url: 'https://huggingface.co/imvladikon/wav2vec2-xls-r-300m-hebrew' },
  hindi_licence: { name: 'Hindi', url: 'https://huggingface.co/theainerd/Wav2Vec2-large-xlsr-hindi' },
  mpl_licence: { name: 'MPL 2.0', url: 'https://www.mozilla.org/en-US/MPL/2.0/' },
  pillow_licence: { name: 'MIT-CMU', url: 'https://github.com/python-pillow/Pillow/blob/main/LICENSE' },
  lgpl_licence: { name: 'LGPL 3.0', url: 'https://www.gnu.org/licenses/lgpl-3.0.html' },
  mms_fa_licence: { name: 'CC BY-NC 4.0', url: 'https://creativecommons.org/licenses/by-nc/4.0/' },
} as const

export type DownloadLicence = keyof typeof downloadLicences

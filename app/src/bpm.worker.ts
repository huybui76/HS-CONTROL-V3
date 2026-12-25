import { tempo, sections, type Bin } from './bpm';
let bins: Bin[] = [];
self.onmessage = ({ data }) => {
  if (data.restore) {
    bins = data.restore;
    return;
  }
  if (data.bins) {
    bins = data.bins;
    self.postMessage({ reading: tempo(bins) });
  } else {
    self.postMessage({ beats: sections(bins, data.bpm, data.phase), key: data.key });
  }
};

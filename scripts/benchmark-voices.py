"""Local benchmark. Run with ~/.graphite/venv/bin/python scripts/benchmark-voices.py on macOS."""
import os
for key in ("OMP_NUM_THREADS","OPENBLAS_NUM_THREADS","VECLIB_MAXIMUM_THREADS","MKL_NUM_THREADS"):
    os.environ[key]="1"
import subprocess
import tempfile
import time
import wave
from pathlib import Path
import numpy as np
import sherpa_onnx as s

RATE = 16000
VOICES = ["Samantha", "Daniel", "Karen"]
LINES = [
    "We need to confirm the project schedule before we invite the rest of the team.",
    "The design group can share a first draft on Thursday morning.",
    "Could we check the budget and review the remaining customer requests?",
    "Yes.",
    "The next step is to send the updated proposal to the regional managers.",
    "I agree.",
    "Can you share the report before our next planning meeting?",
    "Of course.",
    "We should leave enough time for everyone to ask questions.",
    "The new version will include a list of open issues and owners.",
    "Please send the final notes to everyone who joined today.",
    "Thank you for the update and I will see you next week."
]


def generate(folder):
    clips = []
    for i, line in enumerate(LINES):
        file = folder / f"{i}.wav"
        subprocess.run([
            "say", "-v", VOICES[i % 3], "-o", str(file),
            "--file-format=WAVE", "--data-format=LEI16@16000", line,
        ], check=True)
        with wave.open(str(file)) as f:
            assert (f.getframerate(), f.getnchannels(), f.getsampwidth()) == (RATE, 1, 2)
            samples = np.frombuffer(f.readframes(f.getnframes()), dtype='<i2')
        voiced = np.flatnonzero(np.abs(samples.astype(float)) > 100)
        clips.append(samples[max(0, voiced[0] - 400):voiced[-1] + 400])
    return clips


def report(label, ids, elapsed):
    """One-to-one cluster alignment. Missed and overlapping midpoints count as errors."""
    from itertools import permutations
    labels = set(ids) - {-1}
    mapping = labels | {-2, -3, -4}
    correct = max(sum(pred == order[i % 3] for i, pred in enumerate(ids))
                  for order in permutations(mapping, 3))
    print(f"{label}: {correct}/{len(ids)} correct, {ids.count(-1)} abstentions, "
          f"{len(labels)} clusters, {elapsed:.3f}s inference, labels {ids}")


def benchmark(clips):
    import sys
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
    from live_speakers import MODELS, MODEL_FILES, Clusterer
    from diarize_meeting import SEG_REL

    audio = [clip.astype(np.float32) / 32768 for clip in clips]
    meeting = np.concatenate([np.pad(x, (0, RATE // 4)) for x in audio])
    midpoints = []
    pos = 0
    for x in audio:
        midpoints.append((pos + len(x)/2) / RATE)
        pos += len(x) + RATE // 4
    print(f"{len(meeting)/RATE:.2f}s, {len(VOICES)} voices, {s.__version__=}")
    for model in MODEL_FILES:
        cfg = s.SpeakerEmbeddingExtractorConfig(model=str(MODELS / model), num_threads=1)
        if not cfg.validate():
            raise RuntimeError(f"Missing speaker model {model}")
        extractor = s.SpeakerEmbeddingExtractor(cfg)
        for limit in (0.08, 1.2, None):
            # Keep the first three enrollment turns intact. Vary only subsequent clips.
            cluster = Clusterer()
            ids = []
            start = time.perf_counter()
            for i, x in enumerate(audio):
                if limit and i >= 3:
                    x = x[:round(RATE * limit)]
                if len(x) < RATE * 0.6:
                    ids.append(-1)
                    continue
                stream = extractor.create_stream()
                stream.accept_waveform(sample_rate=RATE, waveform=x)
                stream.input_finished()
                ids.append(cluster.assign(extractor.compute(stream), len(x)/RATE)[0])
            report(f"{model} live cap={limit}", ids, time.perf_counter() - start)
        config = s.OfflineSpeakerDiarizationConfig(
            segmentation=s.OfflineSpeakerSegmentationModelConfig(
                pyannote=s.OfflineSpeakerSegmentationPyannoteModelConfig(model=str(MODELS / SEG_REL)),
                num_threads=1),
            embedding=cfg,
            clustering=s.FastClusteringConfig(num_clusters=-1, threshold=0.5),
            min_duration_on=0.3, min_duration_off=0.5)
        if not config.validate():
            raise RuntimeError("Invalid diarization config")
        engine = s.OfflineSpeakerDiarization(config)
        start = time.perf_counter()
        turns = engine.process(meeting).sort_by_start_time()
        elapsed = time.perf_counter() - start
        ids = []
        for middle in midpoints:
            matches = [t.speaker for t in turns if t.start <= middle < t.end]
            ids.append(matches[0] if len(matches) == 1 else -1)
        report(f"{model} pyannote segmentation 3.0 midpoint", ids, elapsed)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir="/private/tmp") as tmp:
        benchmark(generate(Path(tmp)))

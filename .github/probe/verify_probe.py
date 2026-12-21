"""Check the isolated native probe's event order and decoded audio."""
import array
import math
from pathlib import Path
import subprocess
import sys
root=Path(sys.argv[1])
expected='started staged blocked-starting blocked-recording blocked-paused blocked-resumed blocked-stopping blocked-saving blocked-summary saved install-requested installer-returned-ok'.split()
actual=(root/'proof.log').read_text().splitlines()
if actual != expected: raise SystemExit(f'Unexpected probe events: {actual}')
meeting=root/'fictional'
if (meeting/'transcript.txt').read_text().strip()!='Fictional call. Four tones delivered.' or (meeting/'summary.txt').read_text().strip()!='Fictional call completed.': raise SystemExit('Saved text mismatch')
data=subprocess.check_output([sys.argv[2],'-nostdin','-v','error','-i',str(meeting/'audio.mp4'),'-f','f32le','-ac','1','-ar','48000','-'])
samples=array.array('f',data)
if abs(len(samples)-192000)>4800: raise SystemExit('Audio length mismatch')
for i,hz in enumerate((330,440,550,660)):
    mid=samples[i*48000+12000:i*48000+36000]
    power=abs(sum(x*math.cos(math.tau*j*hz/48000) for j,x in enumerate(mid))+1j*sum(x*math.sin(math.tau*j*hz/48000) for j,x in enumerate(mid)))/len(mid)
    if not power>.03: raise SystemExit(f'Missing tone {hz} Hz')
print('Verified seven blocked quits, four seconds of audio, all four tones in order, transcript and summary saved before installer handoff.')

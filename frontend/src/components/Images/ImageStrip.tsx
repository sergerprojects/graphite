'use client';

import { useCallback, useEffect, useRef, useState } from 'react';
import { convertFileSrc } from '@tauri-apps/api/core';
import { ChevronDown, ChevronUp, Camera, Trash2 } from 'lucide-react';
import { toast } from 'sonner';
import { MeetingImage, deleteMeetingImage, listMeetingImages } from '@/lib/capture';
import { listen } from '@tauri-apps/api/event';
import { captureSnapshotNow, getSnapshotStatus, type SnapshotStatus } from '@/lib/capture';
import { ImageViewer, clock } from './ImageViewer';

interface Props {
  /** Meeting folder on disk. */
  folder: string | null | undefined;
  /** Re-check for new snapshots while a meeting is being recorded. */
  live?: boolean;
  paused?: boolean;
  onJump?: (at: number) => void;
}

/** "Images N" stack under the notes. Click to expand, click a picture to enlarge. */
export function ImageStrip(props: Props) {
  return <Gallery key={props.folder} {...props} />;
}

const labels: Record<SnapshotStatus, string> = {
  waiting: 'Waiting for screen share',
  sharing: 'Screen share detected',
  blocked: 'Can’t isolate the presentation yet. Retrying automatically…',
  permission: 'Snapshots need permission · Check Capture settings',
  own: 'Your own presentation is excluded',
  limit: 'Snapshot limit reached for this meeting',
  storage: 'Snapshot couldn’t be saved · Check free space',
  paused: 'Snapshots paused',
  off: 'Snapshots off',
};

function Gallery({ folder, live, paused, onJump }: Props) {
  const [status, setStatus] = useState<SnapshotStatus>('off');
  const [busy, setBusy] = useState(false);
  const inFlight = useRef(false);
  const state = paused && status !== 'off' ? 'paused' : status;
  const canCapture = !!folder && live && (state === 'sharing' || state === 'waiting' || state === 'blocked');

  const [library, setLibrary] = useState<'checking' | 'ready' | 'failed'>('checking');
  const [images, setImages] = useState<MeetingImage[]>([]);
  // While the meeting runs the pictures are always in view, like a filmstrip; on a saved meeting
  // they start folded.
  const [open, setOpen] = useState(!!live);
  const [viewing, setViewing] = useState<number | null>(null);
  const [confirmAll, setConfirmAll] = useState(false);

  const sequence = useRef(0);
  const load = useCallback(() => {
    if (!folder) return;
    const id = ++sequence.current;
    listMeetingImages(folder).then(rows => {
      if (id !== sequence.current) return;
      setImages(rows);
      setLibrary('ready');
    }).catch(() => {
      if (id === sequence.current) setLibrary('failed');
    });
  }, [folder]);

  useEffect(() => {
    load();
    if (!live || !folder) return;
    let active = true;
    let revision = 0;
    const refresh = () => {
      const id = ++revision;
      getSnapshotStatus().then(value => {
        if (active && id === revision) setStatus(value);
      }).catch(() => {});
    };
    const events = [
      listen<SnapshotStatus>('snapshot-status', ({ payload }) => {
        if (!active) return;
        revision++;
        setStatus(payload);
        if (payload === 'sharing') load();
      }),
      listen('snapshot-added', () => { if (active) load(); }),
    ].map(p => p.catch(() => undefined));
    refresh();
    const timer = setInterval(() => { load(); refresh(); }, 5000);
    return () => {
      active = false;
      clearInterval(timer);
      events.forEach(p => void p.then(unlisten => unlisten?.()));
    };
  }, [load, live, folder]);

  const capture = useCallback(async () => {
    if (!canCapture || inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    try {
      await captureSnapshotNow();
      load();
      toast.success('Snapshot saved');
    } catch (e) {
      toast.error(String(e));
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  }, [canCapture, load]);

  useEffect(() => {
    if (!canCapture) return;
    const shortcut = (e: KeyboardEvent) => {
      if (!e.metaKey || !e.shiftKey || e.altKey || e.ctrlKey || e.key.toLowerCase() !== 's' || e.defaultPrevented) return;
      e.preventDefault();
      if (!e.repeat) void capture();
    };
    window.addEventListener('keydown', shortcut);
    return () => window.removeEventListener('keydown', shortcut);
  }, [canCapture, capture]);

  const remove = async (name: string) => {
    if (!folder) return;
    try {
      await deleteMeetingImage(folder, name);
      setImages(prev => prev.filter(i => i.name !== name));
    } catch (e) {
      toast.error(`Could not remove the image: ${e}`);
    }
  };

  const removeAll = async () => {
    if (!folder) return;
    setConfirmAll(false);
    try {
      for (const im of images) await deleteMeetingImage(folder, im.name);
      setImages([]);
    } catch (e) {
      toast.error(`Could not remove all the images: ${e}`);
      load();
    }
  };

  if (!folder || (!images.length && (!live || state === 'off'))) return null;

  // Native 'sharing' confirms a detected share, even on ticks that skip a frame.
  // Only count files returned for this meeting, never a global snapshot event.
  const detail = library === 'failed' ? 'Couldn’t check saved snapshots. Retrying…'
    : library === 'checking' ? ''
    : images.length ? `${images.length} saved`
    : state === 'sharing' && canCapture ? 'No snapshots saved yet. Click Snapshot to capture now.'
    : '';

  return (
    <section className={live ? 'mb-3' : 'mt-6'} aria-label="Images from shared screens">
      {live && state !== 'off' && (
        <div className="flex flex-wrap items-center gap-2 text-xs text-gray-600">
          <button type="button" title="Take a snapshot of shared content (⌘⇧S)"
            aria-label="Take snapshot" aria-keyshortcuts="Meta+Shift+S"
            className="flex shrink-0 items-center gap-1.5 rounded-full border border-gray-200 bg-white px-3 py-1.5 hover:bg-gray-50 disabled:opacity-60"
            disabled={!canCapture || busy} onClick={capture}>
            <Camera className="h-4 w-4" aria-hidden />{busy ? 'Saving…' : 'Snapshot'}
          </button>
          <span role="status">{labels[state]}{detail && ` · ${detail}`}</span>
        </div>
      )}
      {open && images.length > 0 && (
        <div className={live ? 'mt-2 flex gap-2.5 overflow-x-auto pb-1' : 'grid grid-cols-[repeat(auto-fill,minmax(112px,1fr))] gap-2.5'}>
          {images.map((im, i) => (
            <div key={im.name} className={live ? 'group relative w-28 shrink-0' : 'group relative'}>
              <button
                className="block w-full overflow-hidden rounded-lg border border-gray-200 bg-white focus:outline-none focus:ring-2 focus:ring-blue-500"
                onClick={() => setViewing(i)}
                aria-label={`Open image ${i + 1}`}
              >
                {/* eslint-disable-next-line @next/next/no-img-element */}
                <img
                  src={convertFileSrc(im.path)}
                  alt={im.text ? im.text.slice(0, 80) : `Shared screen ${i + 1}`}
                  loading="lazy"
                  className="aspect-[16/10] w-full object-cover transition group-hover:opacity-90"
                />
              </button>
              {im.at != null && onJump && (
                <button type="button" className="absolute bottom-1 left-1 rounded bg-black/75 px-1.5 py-0.5 text-xs tabular-nums text-white hover:underline"
                  aria-label={`Jump to transcript at ${clock(im.at)}`} onClick={() => onJump(im.at!)}>
                  {clock(im.at)}
                </button>
              )}
              <button
                className="absolute right-1 top-1 rounded-full bg-white/90 p-1 text-gray-700 opacity-0 shadow transition hover:bg-white hover:text-red-600 focus:opacity-100 focus:outline-none focus:ring-2 focus:ring-red-500 group-hover:opacity-100"
                onClick={() => remove(im.name)}
                aria-label={`Delete image ${i + 1}`}
                title="Delete this image"
              >
                <Trash2 className="h-3.5 w-3.5" aria-hidden />
              </button>
            </div>
          ))}
        </div>
      )}

      {images.length > 0 && <div className="mt-2 flex flex-wrap items-center justify-end gap-2">
        {open &&
          (confirmAll ? (
            <span className="flex items-center gap-2 text-sm text-gray-700">
              Delete all {images.length}?
              <button className="rounded-md px-2 py-1 text-red-600 hover:bg-red-50" onClick={removeAll}>
                Delete
              </button>
              <button className="rounded-md px-2 py-1 text-gray-600 hover:bg-gray-100" onClick={() => setConfirmAll(false)}>
                Keep
              </button>
            </span>
          ) : (
            <button
              className="rounded-md px-2 py-1 text-sm text-gray-500 hover:bg-gray-100 hover:text-red-600"
              onClick={() => setConfirmAll(true)}
            >
              Delete all
            </button>
          ))}
        <button
          className="flex items-center gap-1.5 rounded-md px-2 py-1 text-sm text-gray-600 hover:bg-gray-100"
          onClick={() => setOpen(o => !o)}
          aria-expanded={open}
        >
          {open ? <ChevronUp className="h-4 w-4" /> : <ChevronDown className="h-4 w-4" />}
          Images
          <span className="rounded-md border border-gray-200 bg-white px-1.5 text-xs">{images.length}</span>
        </button>
      </div>}

      {viewing !== null && images.length > 0 && (
        <ImageViewer
          folder={folder}
          images={images}
          index={Math.min(viewing, images.length - 1)}
          onIndex={setViewing}
          onClose={() => setViewing(null)}
          onDeleted={load}
          onJump={onJump}
        />
      )}
    </section>
  );
}

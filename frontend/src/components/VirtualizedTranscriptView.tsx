'use client';

import { useRef, useReducer, startTransition, useEffect, useMemo, useState, memo, type ReactElement } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { useAutoScroll } from "@/hooks/useAutoScroll";
import { DropdownMenu, DropdownMenuTrigger, DropdownMenuContent, DropdownMenuItem, DropdownMenuLabel } from "./ui/dropdown-menu";
import { ConfidenceIndicator } from "./ConfidenceIndicator";
import { Tooltip, TooltipContent, TooltipTrigger } from "./ui/tooltip";
import { motion } from "framer-motion";
import { Copy, Trash2 } from "lucide-react";
import {
    transcriptDisplayBlocks,
    type TranscriptDisplayBlock,
    type TranscriptDisplaySegment,
} from "@/lib/transcript-display-blocks";

import { toast } from 'sonner';
import { snapshotTarget, type SnapshotJump } from '@/lib/snapshot-jump';

export interface VirtualizedTranscriptViewProps {
    snapshotJump?: SnapshotJump;
    /** Transcript segments to display */
    segments: TranscriptDisplaySegment[];
    /** Join nearby transcript fragments into readable paragraphs. */
    groupSpeakerRows?: boolean;
    /** Whether recording is in progress */
    isRecording?: boolean;
    /** Whether recording is paused */
    isPaused?: boolean;
    /** Whether processing/finalizing transcription */
    isProcessing?: boolean;
    /** Whether stopping */
    isStopping?: boolean;
    /** Mark the current live paragraph */
    enableStreaming?: boolean;
    /** Show confidence indicators */
    showConfidence?: boolean;
    /** Completely disable auto-scroll behavior (for meeting details page) */
    disableAutoScroll?: boolean;

    // Pagination props (infinite scroll)
    hasMore?: boolean;
    isLoadingMore?: boolean;
    totalCount?: number;
    loadedCount?: number;
    onLoadMore?: () => void;
    /** Saved meetings only: remove a line. */
    onDeleteSegment?: (id: string) => void;
    /** Saved meetings only: rename a speaker everywhere in the meeting. */
    onRenameSpeaker?: (from: string, to: string) => void;
}

// Threshold for enabling virtualization (below this, use simple rendering)
const VIRTUALIZATION_THRESHOLD = 10;

// Helper function to format seconds as recording-relative time [MM:SS]
function formatRecordingTime(seconds: number | undefined): string {
    if (seconds === undefined) return '[--:--]';

    const totalSeconds = Math.floor(seconds);
    const minutes = Math.floor(totalSeconds / 60);
    const secs = totalSeconds % 60;

    return `[${minutes.toString().padStart(2, '0')}:${secs.toString().padStart(2, '0')}]`;
}

// A steady colour for each person's name: the same name always gets the same colour.
const NAME_COLORS = ['#974c09', '#4d671b', '#245bb0', '#8230c2', '#0369a1', '#b21e66', '#a1470c', '#5145bf'];
function speakerColor(name: string): string {
    if (name === 'You') return '#047857';
    if (/^(Speaker \d+|Others|Unknown speaker|Speaker uncertain)$/i.test(name)) return '#6b7280';
    let h = 0;
    for (const c of name) h = (h * 31 + c.charCodeAt(0)) >>> 0;
    return NAME_COLORS[Math.imul(h, 0x9e3779b1) >>> 29];
}

function readableSegmentText(text: string): string {
    return text.trim() || '[Silence]';
}

function SegmentTooltip({
    children,
    timestamp,
    confidence,
    showConfidence,
    speaker,
}: {
    children: ReactElement;
    timestamp: number;
    confidence?: number;
    showConfidence: boolean;
    speaker?: string;
}) {
    return (
        <Tooltip>
            <TooltipTrigger asChild>{children}</TooltipTrigger>
            <TooltipContent>
                {formatRecordingTime(timestamp)}
                {speaker && <span> · {speaker}</span>}
                {confidence !== undefined && showConfidence && (
                    <ConfidenceIndicator confidence={confidence} showIndicator={showConfidence} />
                )}
            </TooltipContent>
        </Tooltip>
    );
}

// Keep the original row identifiers inside a paragraph for jumps and line editing.
const TranscriptSegment = memo(function TranscriptSegment({
    block, live, showConfidence, onDelete, onRename,
}: {
    block: TranscriptDisplayBlock;
    live: boolean;
    showConfidence: boolean;
    onDelete?: (id: string) => void;
    onRename?: (from: string, to: string) => void;
}) {
    const [renaming, setRenaming] = useState(false);
    const [draft, setDraft] = useState('');
    const rows = block.segments;
    const first = rows[0];
    const speaker = block.partialSpeaker || block.speaker || 'Unknown speaker';
    const color = speakerColor(speaker);
    const canRename = onRename && block.speaker && speaker !== 'You'
        && rows.every(row => row.speaker === speaker) && !block.mixedAttribution;
    const finishRename = () => {
        const to = draft.trim();
        if (to && canRename && to !== speaker) onRename(speaker, to);
        setRenaming(false);
    };
    const pieces = rows.map((row, i) => {
        const text = readableSegmentText(row.text);
        return i && !/^[.,!?%:;…。，！？’)]/.test(text) ? ' ' + text : text;
    });
    const label = "speaker-label mb-1 text-[13px] font-semibold";
    const timestamp = formatRecordingTime(first.timestamp).slice(1, -1);
    const deleteIcon = <Trash2 className="h-3.5 w-3.5" />;
    const deleteClass = "rounded p-1 text-muted-foreground hover:bg-red-50 hover:text-red-600";
    return (
        <div className="group flex min-w-0 gap-3 pb-4" style={{ '--speaker-color': color } as React.CSSProperties}>
            <span className="shrink-0 pt-0.5 font-mono text-xs tabular-nums text-muted-foreground">{timestamp}</span>
            <div className="flex min-w-0 flex-1 flex-col items-start">
                {renaming ? (
                    <input autoFocus value={draft} onChange={e => setDraft(e.target.value)}
                        onBlur={finishRename} onKeyDown={e => {
                            if (e.key === 'Enter') e.currentTarget.blur();
                            if (e.key === 'Escape') setRenaming(false);
                        }}
                        className="mb-1 w-40 rounded border bg-background px-1.5 text-sm"
                        aria-label="Speaker name" />
                ) : canRename ? (
                    <button type="button" className={label + ' hover:underline'} title="Rename this speaker"
                        onClick={() => { setDraft(speaker); setRenaming(true); }}>{speaker}</button>
                ) : <span className={label}>{speaker}{block.partialSpeaker &&
                    <span className="ml-2 font-normal text-muted-foreground">Speaker unclear for underlined words</span>}</span>}
                <div className="flex max-w-full items-center gap-1">
                    <p className="min-w-0 max-w-[76ch] break-words rounded-2xl rounded-tl px-3.5 py-2 text-[15px] leading-relaxed text-foreground bg-muted"
                        style={{ backgroundColor: 'color-mix(in srgb, var(--speaker-color) 9%, hsl(var(--muted)))' }}>
                        {rows.map((row, i) => (
                            <SegmentTooltip key={row.id} timestamp={row.timestamp} confidence={row.confidence}
                                showConfidence={showConfidence} speaker={row.speaker !== speaker ? row.speaker ?? 'Unknown speaker' : undefined}>
                                <span id={`segment-${row.id}`} className={block.partialSpeaker && row.speaker !== speaker
                                    ? 'underline decoration-dotted underline-offset-4'
                                    : live && row.isPartial ? 'opacity-70' : undefined}>{pieces[i]}</span>
                            </SegmentTooltip>
                        ))}
                        {live && <span aria-hidden className="ml-1 inline-block animate-pulse text-muted-foreground motion-reduce:animate-none">···</span>}
                    </p>
                    <div className="flex shrink-0 flex-wrap gap-0.5 opacity-0 transition-opacity group-hover:opacity-100 focus-within:opacity-100">
                        <button type="button" className="rounded p-1 text-muted-foreground hover:bg-muted"
                            aria-label={rows.length > 1 ? "Copy this paragraph" : "Copy this line"}
                            onClick={() => navigator.clipboard.writeText(pieces.join('')).catch(() => toast.error('Could not copy transcript.'))}>
                            <Copy className="h-3.5 w-3.5" />
                        </button>
                        {onDelete && (rows.length === 1 ? (
                            <button type="button" className={deleteClass} aria-label="Delete this line" onClick={() => onDelete(first.id)}>
                                {deleteIcon}
                            </button>
                        ) : (
                            <DropdownMenu>
                                <DropdownMenuTrigger className={deleteClass} aria-label="Choose a line to delete">{deleteIcon}</DropdownMenuTrigger>
                                <DropdownMenuContent align="end" className="max-h-64 max-w-[min(22rem,80vw)] overflow-y-auto">
                                    <DropdownMenuLabel>Delete a line</DropdownMenuLabel>
                                    {rows.map(row => <DropdownMenuItem key={row.id} onSelect={() => onDelete(row.id)}>
                                        <span className="mr-2 shrink-0 font-mono text-xs">{formatRecordingTime(row.timestamp)}</span>
                                        <span className="break-words">{row.text}</span>
                                    </DropdownMenuItem>)}
                                </DropdownMenuContent>
                            </DropdownMenu>
                        ))}
                    </div>
                </div>
            </div>
        </div>
    );
});

export const VirtualizedTranscriptView: React.FC<VirtualizedTranscriptViewProps> = ({
    segments,
    snapshotJump,
    groupSpeakerRows = true,
    isRecording = false,
    isPaused = false,
    isProcessing = false,
    isStopping = false,
    enableStreaming = false,
    showConfidence = true,
    disableAutoScroll = false,
    hasMore = false,
    isLoadingMore = false,
    totalCount = 0,
    loadedCount = 0,
    onLoadMore,
    onDeleteSegment,
    onRenameSpeaker,
}) => {
    const blocks = useMemo(
        () => transcriptDisplayBlocks(segments, groupSpeakerRows),
        [segments, groupSpeakerRows],
    );
    const useVirtualization = blocks.length >= VIRTUALIZATION_THRESHOLD;

    // Create scroll ref first - shared between virtualizer and auto-scroll hook
    const scrollRef = useRef<HTMLDivElement>(null);
    // Ref for infinite scroll trigger element
    const loadMoreTriggerRef = useRef<HTMLDivElement>(null);

    // Force re-render without flushSync (avoids React warning)
    const [, rerender] = useReducer((x: number) => x + 1, 0);

    // Setup virtualizer for efficient rendering of large lists
    const virtualizer = useVirtualizer({
        count: blocks.length,
        getItemKey: index => blocks[index].segments[0].id,
        getScrollElement: () => scrollRef.current,
        estimateSize: () => 94, // Estimated height per segment
        overscan: 10, // Render extra items above/below viewport
        onChange: () => {
            startTransition(() => {
                rerender();
            });
        },
    });

    // Custom hook for auto-scrolling (supports both virtualized and non-virtualized)
    const { setAutoScroll } = useAutoScroll({
        scrollRef,
        segments,
        isRecording,
        isPaused,
        virtualizer,
        // Follow incoming raw rows even when they grow an existing paragraph.
        virtualizationThreshold: useVirtualization ? 0 : Infinity,
        disableAutoScroll: disableAutoScroll || !!snapshotJump,
    });

    const pageAttempt = useRef<{ request: SnapshotJump; count: number }>();
    useEffect(() => {
        if (!snapshotJump || isLoadingMore) return;
        const target = snapshotTarget(blocks, snapshotJump.at, hasMore);
        if (target === 'load' && onLoadMore) {
            // The pagination hook debounces for 100 ms. Stop on errors or stalled pages.
            if (pageAttempt.current?.request !== snapshotJump || pageAttempt.current.count !== segments.length) {
                const timer = setTimeout(() => {
                    pageAttempt.current = { request: snapshotJump, count: segments.length };
                    onLoadMore();
                }, 120);
                return () => clearTimeout(timer);
            }
        }
        if (!target || target === 'load') {
            toast.info('No transcript available at this time.');
            snapshotJump.done();
            return;
        }
        setAutoScroll(false);
        if (useVirtualization) virtualizer.scrollToIndex(target.index, { align: 'center' });
        let attempts = 0;
        const center = () => {
            const line = document.getElementById(`segment-${target.id}`);
            if (line && scrollRef.current?.contains(line)) {
                line.scrollIntoView({ block: 'center' });
                line.animate?.([{ backgroundColor: 'rgba(230, 177, 56, .45)' }, { backgroundColor: 'transparent' }], 2200);
            } else if (++attempts < 12) {
                frame = requestAnimationFrame(center);
                return;
            }
            snapshotJump.done();
        };
        let frame = requestAnimationFrame(center);
        return () => cancelAnimationFrame(frame);
    }, [snapshotJump, blocks, hasMore, isLoadingMore, onLoadMore, segments.length, setAutoScroll, useVirtualization, virtualizer]);

    // Show each revision immediately. A second, character-by-character animation can
    // replay stale partial text after the recognizer has already corrected it.
    const renderBlock = (block: TranscriptDisplayBlock, index: number) => (
        <TranscriptSegment block={block}
            live={enableStreaming && isRecording && !isPaused && !isStopping && !isProcessing && index === blocks.length - 1}
            showConfidence={showConfidence} onDelete={onDeleteSegment} onRename={onRenameSpeaker} />
    );

    // Infinite scroll: IntersectionObserver to trigger loading more
    useEffect(() => {
        if (!onLoadMore || !hasMore || isLoadingMore || isRecording || segments.length === 0) {
            return;
        }

        const triggerElement = loadMoreTriggerRef.current;
        if (!triggerElement) return;

        const observer = new IntersectionObserver(
            (entries) => {
                if (entries[0].isIntersecting && hasMore && !isLoadingMore) {
                    onLoadMore();
                }
            },
            {
                root: null,
                rootMargin: '100px',
                threshold: 0,
            }
        );

        observer.observe(triggerElement);

        return () => observer.disconnect();
    }, [hasMore, isLoadingMore, onLoadMore, isRecording, segments.length]);

    // Scroll-based fallback for fast scrolling
    useEffect(() => {
        if (!onLoadMore || !hasMore || isLoadingMore || isRecording) return;

        const scrollElement = scrollRef.current;
        if (!scrollElement) return;

        let ticking = false;

        const handleScroll = () => {
            if (ticking || isLoadingMore || !hasMore) return;

            ticking = true;
            requestAnimationFrame(() => {
                const { scrollTop, scrollHeight, clientHeight } = scrollElement;
                const scrollBottom = scrollHeight - scrollTop - clientHeight;

                // Trigger load when within 200px of bottom
                if (scrollBottom < 200 && hasMore && !isLoadingMore) {
                    onLoadMore();
                }
                ticking = false;
            });
        };

        scrollElement.addEventListener('scroll', handleScroll, { passive: true });
        return () => scrollElement.removeEventListener('scroll', handleScroll);
    }, [onLoadMore, hasMore, isLoadingMore, isRecording]);

    return (
        <div ref={scrollRef} className="flex flex-col h-full overflow-y-auto px-4 py-2">

            <div>
            {segments.length === 0 ? (
                // Empty state
                <motion.div
                    initial={{ opacity: 0 }}
                    animate={{ opacity: 1 }}
                    className="text-center text-gray-500 mt-8"
                >
                    {isRecording ? (
                        <>
                            <div className="flex items-center justify-center mb-3">
                                <div className={`w-3 h-3 rounded-full ${isPaused ? 'bg-orange-500' : 'bg-blue-500 animate-pulse'}`}></div>
                            </div>
                            <p className="text-sm text-gray-600">
                                {isPaused ? 'Paused' : 'Listening for speech...'}
                            </p>
                            <p className="text-xs mt-1 text-gray-400">
                                {isPaused ? 'Click resume to keep going' : 'Speak to see live transcription'}
                            </p>
                        </>
                    ) : (
                        <>
                            <p className="text-lg font-semibold">No transcript yet</p>
                            <p className="text-xs mt-1">Start transcribing to see the live transcript</p>
                        </>
                    )}
                </motion.div>
            ) : useVirtualization ? (
                // Virtualized rendering for large lists
                <>
                    <div
                        style={{
                            height: virtualizer.getTotalSize(),
                            width: "100%",
                            position: "relative",
                        }}
                    >
                        {virtualizer.getVirtualItems().map((virtualRow) => {
                            const block = blocks[virtualRow.index];

                            return (
                                <div
                                    key={virtualRow.key}
                                    data-index={virtualRow.index}
                                    ref={virtualizer.measureElement}
                                    style={{
                                        position: "absolute",
                                        top: 0,
                                        left: 0,
                                        width: "100%",
                                        transform: `translateY(${virtualRow.start}px)`,
                                    }}
                                >
                                    {renderBlock(block, virtualRow.index)}
                                </div>
                            );
                        })}
                    </div>

                    {/* Infinite scroll trigger and loading indicator */}
                    {(hasMore || isLoadingMore) && !isRecording && segments.length > 0 && (
                        <div ref={loadMoreTriggerRef} className="flex justify-center items-center py-4 mt-2">
                            {isLoadingMore ? (
                                <div className="flex items-center gap-2 text-gray-500">
                                    <div className="w-4 h-4 border-2 border-gray-300 border-t-gray-600 rounded-full animate-spin" />
                                    <span className="text-sm">Loading more...</span>
                                </div>
                            ) : hasMore && totalCount > 0 ? (
                                <span className="text-sm text-gray-400">
                                    Showing {loadedCount} of {totalCount} segments
                                </span>
                            ) : null}
                        </div>
                    )}

                </>
            ) : (
                // Small lists can render immediately without reanimating revised speech
                <>
                    <div className="space-y-1">
                        {blocks.map((block, index) => (
                            <div key={block.segments[0].id}>
                                {renderBlock(block, index)}
                            </div>
                        ))}
                    </div>

                    {/* Infinite scroll trigger (for small lists that grow) */}
                    {(hasMore || isLoadingMore) && !isRecording && segments.length > 0 && (
                        <div ref={loadMoreTriggerRef} className="flex justify-center items-center py-4 mt-2">
                            {isLoadingMore ? (
                                <div className="flex items-center gap-2 text-gray-500">
                                    <div className="w-4 h-4 border-2 border-gray-300 border-t-gray-600 rounded-full animate-spin" />
                                    <span className="text-sm">Loading more...</span>
                                </div>
                            ) : hasMore && totalCount > 0 ? (
                                <span className="text-sm text-gray-400">
                                    Showing {loadedCount} of {totalCount} segments
                                </span>
                            ) : null}
                        </div>
                    )}

                </>
            )}
            </div>
        </div>
    );
};

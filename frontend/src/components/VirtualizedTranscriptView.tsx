'use client';

import { useCallback, useRef, useReducer, startTransition, useEffect, useMemo, useState, memo, type ReactElement } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { useAutoScroll } from "@/hooks/useAutoScroll";
import { useTranscriptStreaming } from "@/hooks/useTranscriptStreaming";
import { ConfidenceIndicator } from "./ConfidenceIndicator";
import { Tooltip, TooltipContent, TooltipTrigger } from "./ui/tooltip";
import { RecordingStatusBar } from "./RecordingStatusBar";
import { motion, AnimatePresence } from "framer-motion";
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
    /** Join nearby live fragments into readable paragraphs. */
    groupSpeakerRows?: boolean;
    /** Whether recording is in progress */
    isRecording?: boolean;
    /** Whether recording is paused */
    isPaused?: boolean;
    /** Whether processing/finalizing transcription */
    isProcessing?: boolean;
    /** Whether stopping */
    isStopping?: boolean;
    /** Enable streaming effect for latest segment */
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

// Helper function to remove filler words and repetitions
function cleanStopWords(text: string): string {
    const stopWords = ['uh', 'um', 'er', 'ah', 'hmm', 'hm', 'eh', 'oh'];

    let cleanedText = text;
    stopWords.forEach(word => {
        const pattern = new RegExp(`\\b${word}\\b[,\\s]*`, 'gi');
        cleanedText = cleanedText.replace(pattern, ' ');
    });

    return cleanedText.replace(/\s+/g, ' ').trim();
}

// A steady colour for each person's name: the same name always gets the same colour.
const NAME_COLORS = ['#d97706', '#7c9a1e', '#2563eb', '#9333ea', '#0d9488', '#db2777', '#b45309', '#4f46e5'];
function speakerColor(name: string): string {
    if (/^(Speaker \d+|Others)$/.test(name)) return '#6b7280';
    let h = 0;
    for (const c of name) h = (h * 31 + c.charCodeAt(0)) >>> 0;
    return NAME_COLORS[h % NAME_COLORS.length];
}

function readableSegmentText(text: string): string {
    return cleanStopWords(text) || (text.trim() === '' ? '[Silence]' : text);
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

// Memoized transcript segment or live paragraph.
const TranscriptSegment = memo(function TranscriptSegment({
    id,
    timestamp,
    text,
    confidence,
    isStreaming,
    showConfidence,
    speaker,
    rawSpeaker,
    paragraph,
    mixedAttribution,
    streamingFragment,
    onDelete,
    onRename,
}: {
    id: string;
    timestamp: number;
    text: string;
    confidence?: number;
    isStreaming: boolean;
    showConfidence: boolean;
    speaker?: string; // "You" / "Others"; omitted when same as previous segment
    rawSpeaker?: string; // this line's real speaker (for renaming)
    paragraph?: TranscriptDisplaySegment[];
    mixedAttribution?: boolean;
    streamingFragment?: { id: string; text: string };
    onDelete?: (id: string) => void;
    onRename?: (from: string, to: string) => void;
}) {
    const [renaming, setRenaming] = useState(false);
    const [draft, setDraft] = useState('');
    const finishRename = () => {
        const to = draft.trim();
        if (to && rawSpeaker && to !== rawSpeaker) onRename?.(rawSpeaker, to);
        setRenaming(false);
    };
    const displayText = readableSegmentText(text);
    const paragraphText = paragraph?.map(segment => readableSegmentText(
        streamingFragment?.id === segment.id ? streamingFragment.text : segment.text,
    ));

    const mine = rawSpeaker === 'You';
    const bubble = mine
        ? 'bg-lime-100 text-gray-900'
        : isStreaming
            ? 'bg-gray-100 border border-gray-200 text-gray-800'
            : 'bg-stone-200/70 text-gray-900';

    return (
        <div id={paragraph ? undefined : `segment-${id}`} className={`group mb-1.5 flex flex-col ${mine ? 'items-end' : 'items-start'}`}>
            {speaker && !mine && !renaming && (
                <span
                    className={`speaker-label mb-0.5 mt-2 text-xs font-semibold ${onRename ? 'cursor-pointer hover:underline' : ''}`}
                    style={{ '--speaker-color': speakerColor(speaker) } as React.CSSProperties}
                    title={onRename ? 'Click to rename this speaker' : undefined}
                    onClick={() => {
                        if (onRename && rawSpeaker) {
                            setDraft(rawSpeaker);
                            setRenaming(true);
                        }
                    }}
                >
                    {speaker}
                </span>
            )}
            {renaming && (
                <input
                    autoFocus
                    value={draft}
                    onChange={e => setDraft(e.target.value)}
                    onBlur={finishRename}
                    onKeyDown={e => {
                        if (e.key === 'Enter') finishRename();
                        if (e.key === 'Escape') setRenaming(false);
                    }}
                    className="mb-0.5 w-40 rounded border border-gray-300 px-1.5 py-0.5 text-xs outline-none focus:border-blue-500"
                    aria-label="Speaker name"
                />
            )}
            <div className={`flex max-w-[92%] items-center gap-1.5 ${mine ? 'flex-row-reverse' : ''}`}>
                {paragraph ? (
                    <p className={`min-w-0 break-words rounded-2xl px-3.5 py-2 text-[15px] leading-relaxed ${bubble}`}>
                        {paragraph.map((segment, index) => (
                            <SegmentTooltip
                                key={segment.id}
                                timestamp={segment.timestamp}
                                confidence={segment.confidence}
                                showConfidence={showConfidence}
                                speaker={mixedAttribution ? segment.speaker ?? 'Unknown speaker' : undefined}
                            >
                                <span id={`segment-${segment.id}`}>{index > 0 && ' '}{paragraphText?.[index]}</span>
                            </SegmentTooltip>
                        ))}
                    </p>
                ) : (
                    <SegmentTooltip timestamp={timestamp} confidence={confidence} showConfidence={showConfidence}>
                        <p className={`rounded-2xl px-3.5 py-2 text-[15px] leading-relaxed ${bubble}`}>{displayText}</p>
                    </SegmentTooltip>
                )}
                {!isStreaming && (
                    <div className="flex flex-shrink-0 gap-0.5 opacity-0 transition-opacity group-hover:opacity-100 focus-within:opacity-100">
                        <button
                            className="rounded p-1 text-gray-400 hover:bg-gray-100 hover:text-gray-700"
                            aria-label={paragraph ? "Copy this paragraph" : "Copy this line"}
                            title="Copy"
                            onClick={() => navigator.clipboard.writeText(paragraphText?.join(' ') ?? displayText).catch(() => {})}
                        >
                            <Copy className="h-3.5 w-3.5" />
                        </button>
                        {onDelete && (
                            <button
                                className="rounded p-1 text-gray-400 hover:bg-red-50 hover:text-red-600"
                                aria-label="Delete this line"
                                title="Delete"
                                onClick={() => onDelete(id)}
                            >
                                <Trash2 className="h-3.5 w-3.5" />
                            </button>
                        )}
                    </div>
                )}
            </div>
        </div>
    );
});

export const VirtualizedTranscriptView: React.FC<VirtualizedTranscriptViewProps> = ({
    segments,
    snapshotJump,
    groupSpeakerRows = false,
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
        estimateSize: () => 60, // Estimated height per segment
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

    // Streaming text effect hook (typewriter animation for new transcripts)
    const { streamingSegmentId, getDisplayText } = useTranscriptStreaming(
        segments,
        isRecording,
        enableStreaming
    );

    const renderBlock = (block: TranscriptDisplayBlock, index: number) => {
        const segment = block.segments[0];
        const previousSpeaker = blocks[index - 1]?.speaker;
        const paragraph = block.segments.length > 1 ? block.segments : undefined;
        const streaming = paragraph?.find(row => row.id === streamingSegmentId);
        const streamingText = streaming && getDisplayText(streaming);
        const streamingFragment = streaming && streamingText !== streaming.text
            ? { id: streaming.id, text: streamingText ?? streaming.text }
            : undefined;

        return (
            <TranscriptSegment
                id={segment.id}
                timestamp={segment.timestamp}
                text={getDisplayText(segment)}
                confidence={segment.confidence}
                isStreaming={paragraph ? !!streamingFragment : streamingSegmentId === segment.id}
                showConfidence={showConfidence}
                speaker={block.speaker !== previousSpeaker ? block.speaker : undefined}
                rawSpeaker={block.speaker}
                paragraph={paragraph}
                mixedAttribution={block.mixedAttribution}
                streamingFragment={streamingFragment}
                onDelete={onDeleteSegment}
                onRename={onRenameSpeaker}
            />
        );
    };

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
            {/* Recording Status Bar - Sticky at top, always visible when recording */}
            <AnimatePresence>
                {isRecording && (
                    <div className="sticky top-0 z-10 bg-white pb-2">
                        <RecordingStatusBar isPaused={isPaused} />
                    </div>
                )}
            </AnimatePresence>

            {/* Content - add padding when recording to prevent overlap */}
            <div className={isRecording ? 'pt-2' : ''}>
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
                            <p className="text-lg font-semibold">Welcome to meetily!</p>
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

                    {/* Listening indicator when recording */}
                    {!isStopping && isRecording && !isPaused && !isProcessing && segments.length > 0 && (
                        <motion.div
                            initial={{ opacity: 0 }}
                            animate={{ opacity: 1 }}
                            exit={{ opacity: 0 }}
                            className="flex items-center gap-2 mt-4 text-gray-500"
                        >
                            <div className="w-2 h-2 bg-blue-500 rounded-full animate-pulse"></div>
                            <span className="text-sm">Listening...</span>
                        </motion.div>
                    )}
                </>
            ) : (
                // Simple rendering for small lists (better animations)
                <>
                    <div className="space-y-1">
                        {blocks.map((block, index) => (
                            <motion.div
                                key={block.segments[0].id}
                                initial={{ opacity: 0, y: 5 }}
                                animate={{ opacity: 1, y: 0 }}
                                transition={{ duration: 0.15 }}
                            >
                                {renderBlock(block, index)}
                            </motion.div>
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

                    {/* Listening indicator when recording */}
                    {!isStopping && isRecording && !isPaused && !isProcessing && segments.length > 0 && (
                        <motion.div
                            initial={{ opacity: 0 }}
                            animate={{ opacity: 1 }}
                            exit={{ opacity: 0 }}
                            className="flex items-center gap-2 mt-4 text-gray-500"
                        >
                            <div className="w-2 h-2 bg-blue-500 rounded-full animate-pulse"></div>
                            <span className="text-sm">Listening...</span>
                        </motion.div>
                    )}
                </>
            )}
            </div>
        </div>
    );
};

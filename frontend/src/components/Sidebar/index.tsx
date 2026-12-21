'use client';

import React, { useState, useEffect } from 'react';
import Image from 'next/image';
import { ReleaseNotes } from './ReleaseNotes';
import { getVersion } from '@tauri-apps/api/app';
import { MergeMeetingsDialog, useMergeDrag } from "./MergeMeetingsDialog";
import { Merge, Ellipsis, FileText, Settings, PanelLeftClose, PanelLeftOpen, Home, Trash2, Mic, AudioLines, Pencil, NotebookPen, Upload } from 'lucide-react';
import { useRouter, usePathname } from 'next/navigation';
import { useSidebar } from './SidebarProvider';
import { FeedbackLink } from './FeedbackLink';
import { SidebarMeetingSearch } from './SidebarMeetingSearch';
import { SidebarUpdateBadge } from '@/components/UpdateNotice';
import type { CurrentMeeting } from '@/components/Sidebar/SidebarProvider';
import { ConfirmationModal } from '../ConfirmationModel/confirmation-modal';
import { ModelConfig } from '@/components/ModelSettingsModal';
import { TranscriptModelProps } from '@/components/TranscriptSettings';
import Analytics from '@/lib/analytics';
import { invoke } from '@tauri-apps/api/core';
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from '@/components/ui/tooltip';
import { toast } from 'sonner';
import { useRecordingState } from '@/contexts/RecordingStateContext';
import { useImportDialog } from '@/contexts/ImportDialogContext';
import { useConfig } from '@/contexts/ConfigContext';
import { FolderChip } from '@/components/Folders/FolderChip';
import { FolderBar } from '@/components/Folders/FolderBar';
import { setLiveFocus, useLiveFocus } from '@/lib/liveView';
import { FOLDERS_CHANGED, meetingFolders, setMeetingFolder } from '@/lib/folders';

import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogTitle,
} from "@/components/ui/dialog"
import { VisuallyHidden } from "@/components/ui/visually-hidden"

import { MessageToast } from '../MessageToast';
import { ComplianceNotification } from '../ComplianceNotification';

interface SidebarItem {
  id: string;
  title: string;
  type: 'folder' | 'file';
  children?: SidebarItem[];
  createdAt?: string;
}

const Sidebar: React.FC = () => {
  const router = useRouter();
  const pathname = usePathname();
  const {
    currentMeeting,
    setCurrentMeeting,
    sidebarItems,
    isCollapsed,
    toggleCollapse,
    handleRecordingToggle,
    meetings,
    setMeetings,
    refetchMeetings,
    serverAddress
  } = useSidebar();

  // Get recording state from RecordingStateContext (single source of truth)
  const { isRecording } = useRecordingState();
  const { openImportDialog } = useImportDialog();
  const { betaFeatures } = useConfig();
  const liveFocused = useLiveFocus();
  const isHomePage = pathname === '/' && !(isRecording && liveFocused);
  const [actionsFor, setActionsFor] = useState<string | null>(null);
  const [mergeIds, setMergeIds] = useState<string[] | null>(null);

  const recordingAction = () => {
    if (!isRecording) return handleRecordingToggle();
    setLiveFocus(true);
    router.push('/');
  };
  const recordingLabel = isRecording ? 'Return to live note' : 'Start transcribing';
  const selection = 'bg-[#86133a]/[0.07] text-[#86133a] dark:bg-[#e48fa6]/10 dark:text-[#e48fa6]';
  const [appVersion, setAppVersion] = useState('');
  useEffect(() => {
    getVersion().then(setAppVersion).catch(() => {});
  }, []);
  const [showModelSettings, setShowModelSettings] = useState(false);
  const [modelConfig, setModelConfig] = useState<ModelConfig>({
    provider: 'ollama',
    model: '',
    whisperModel: '',
    apiKey: null,
    ollamaEndpoint: null
  });
  const [transcriptModelConfig, setTranscriptModelConfig] = useState<TranscriptModelProps>({
    provider: 'parakeet',
    model: 'parakeet-tdt-0.6b-v3-int8',
  });
  const [settingsSaveSuccess, setSettingsSaveSuccess] = useState<boolean | null>(null);

  // State for edit modal
  const [editModalState, setEditModalState] = useState<{ isOpen: boolean; meetingId: string | null; currentTitle: string }>({
    isOpen: false,
    meetingId: null,
    currentTitle: ''
  });
  const [editingTitle, setEditingTitle] = useState<string>('');

  const [deleteModalState, setDeleteModalState] = useState<{ isOpen: boolean; itemId: string | null }>({ isOpen: false, itemId: null });

  useEffect(() => {
    // Note: Don't set hardcoded defaults - let DB be the source of truth
    const fetchModelConfig = async () => {
      // Only make API call if serverAddress is loaded
      if (!serverAddress) {
        console.log('Waiting for server address to load before fetching model config');
        return;
      }

      try {
        const data = await invoke('api_get_model_config') as any;
        if (data && data.provider !== null) {
          // Fetch API key if not included and provider requires it
          if (data.provider !== 'ollama' && !data.apiKey) {
            try {
              const apiKeyData = await invoke('api_get_api_key', {
                provider: data.provider
              }) as string;
              data.apiKey = apiKeyData;
            } catch (err) {
              console.error('Failed to fetch API key:', err);
            }
          }
          setModelConfig(data);
        }
      } catch (error) {
        console.error('Failed to fetch model config:', error);
      }
    };

    fetchModelConfig();
  }, [serverAddress]);


  useEffect(() => {
    // Note: Don't set hardcoded defaults - let DB be the source of truth
    const fetchTranscriptSettings = async () => {
      // Only make API call if serverAddress is loaded
      if (!serverAddress) {
        console.log('Waiting for server address to load before fetching transcript settings');
        return;
      }

      try {
        const data = await invoke('api_get_transcript_config') as any;
        if (data && data.provider !== null) {
          setTranscriptModelConfig(data);
        }
      } catch (error) {
        console.error('Failed to fetch transcript settings:', error);
      }
    };
    fetchTranscriptSettings();
  }, [serverAddress]);

  // Listen for model config updates from other components
  useEffect(() => {
    const setupListener = async () => {
      const { listen } = await import('@tauri-apps/api/event');
      const unlisten = await listen<ModelConfig>('model-config-updated', (event) => {
        console.log('Sidebar received model-config-updated event:', event.payload);
        setModelConfig(event.payload);
      });

      return unlisten;
    };

    let cleanup: (() => void) | undefined;
    setupListener().then(fn => cleanup = fn);

    return () => {
      cleanup?.();
    };
  }, []);



  // Handle model config save
  const handleSaveModelConfig = async (config: ModelConfig) => {
    try {
      await invoke('api_save_model_config', {
        provider: config.provider,
        model: config.model,
        whisperModel: config.whisperModel,
        apiKey: config.apiKey,
        ollamaEndpoint: config.ollamaEndpoint,
      });

      setModelConfig(config);
      console.log('Model config saved successfully');
      setSettingsSaveSuccess(true);

      // Emit event to sync other components
      const { emit } = await import('@tauri-apps/api/event');
      await emit('model-config-updated', config);

      // Track settings change
      await Analytics.trackSettingsChanged('model_config', `${config.provider}_${config.model}`);
    } catch (error) {
      console.error('Error saving model config:', error);
      setSettingsSaveSuccess(false);
    }
  };

  const handleSaveTranscriptConfig = async (updatedConfig?: TranscriptModelProps) => {
    try {
      const configToSave = updatedConfig || transcriptModelConfig;
      const payload = {
        provider: configToSave.provider,
        model: configToSave.model,
        apiKey: configToSave.apiKey ?? null
      };
      console.log('Saving transcript config with payload:', payload);

      await invoke('api_save_transcript_config', {
        provider: payload.provider,
        model: payload.model,
        apiKey: payload.apiKey,
      });


      setSettingsSaveSuccess(true);

      // Track settings change
      const transcriptConfigToSave = updatedConfig || transcriptModelConfig;
      await Analytics.trackSettingsChanged('transcript_config', `${transcriptConfigToSave.provider}_${transcriptConfigToSave.model}`);
    } catch (error) {
      console.error('Failed to save transcript config:', error);
      setSettingsSaveSuccess(false);
    }
  };

  const handleDelete = async (itemId: string) => {
    console.log('Deleting item:', itemId);
    const payload = {
      meetingId: itemId
    };

    try {
      const { invoke } = await import('@tauri-apps/api/core');
      await invoke('api_delete_meeting', {
        meetingId: itemId,
      });
      console.log('Meeting deleted successfully');
      const updatedMeetings = meetings.filter((m: CurrentMeeting) => m.id !== itemId);
      setMeetings(updatedMeetings);

      // Track meeting deletion
      Analytics.trackMeetingDeleted(itemId);

      // Show success toast
      toast.success("Meeting deleted successfully", {
        description: "Removed from the library. Recording files and exports may remain on disk."
      });

      // If deleting the active meeting, navigate to home
      if (currentMeeting?.id === itemId) {
        setCurrentMeeting({ id: 'intro-call', title: '+ New Call' });
        router.push('/');
      }
    } catch (error) {
      console.error('Failed to delete meeting:', error);
      toast.error("Failed to delete meeting", {
        description: error instanceof Error ? error.message : String(error)
      });
    }
  };

  const handleDeleteConfirm = () => {
    if (deleteModalState.itemId) {
      handleDelete(deleteModalState.itemId);
    }
    setDeleteModalState({ isOpen: false, itemId: null });
  };

  // Handle modal editing of meeting names
  const handleEditStart = (meetingId: string, currentTitle: string) => {
    setEditModalState({
      isOpen: true,
      meetingId: meetingId,
      currentTitle: currentTitle
    });
    setEditingTitle(currentTitle);
  };

  const handleEditConfirm = async () => {
    const newTitle = editingTitle.trim();
    const meetingId = editModalState.meetingId;

    if (!meetingId) return;

    // Prevent empty titles
    if (!newTitle) {
      toast.error("Meeting title cannot be empty");
      return;
    }

    try {
      await invoke('api_save_meeting_title', {
        meetingId: meetingId,
        title: newTitle,
      });

      // Update local state
      const updatedMeetings = meetings.map((m: CurrentMeeting) =>
        m.id === meetingId ? { ...m, title: newTitle } : m
      );
      setMeetings(updatedMeetings);

      // Update current meeting if it's the one being edited
      if (currentMeeting?.id === meetingId) {
        setCurrentMeeting({ id: meetingId, title: newTitle });
      }

      // Track the edit
      Analytics.trackButtonClick('edit_meeting_title', 'sidebar');

      toast.success("Meeting title updated successfully");

      // Close modal and reset state
      setEditModalState({ isOpen: false, meetingId: null, currentTitle: '' });
      setEditingTitle('');
    } catch (error) {
      console.error('Failed to update meeting title:', error);
      toast.error("Failed to update meeting title", {
        description: error instanceof Error ? error.message : String(error)
      });
    }
  };

  const handleEditCancel = () => {
    setEditModalState({ isOpen: false, meetingId: null, currentTitle: '' });
    setEditingTitle('');
  };

  // Expose setShowModelSettings to window for Rust tray to call
  useEffect(() => {
    (window as any).openSettings = () => {
      setShowModelSettings(true);
    };

    // Cleanup on unmount
    return () => {
      delete (window as any).openSettings;
    };
  }, []);

  const renderCollapsedIcons = () => {
    if (!isCollapsed) return null;

    const isMeetingPage = pathname?.includes('/meeting-details');
    const isSettingsPage = pathname === '/settings';

    return (
      <TooltipProvider>
        <div className="flex flex-col items-center gap-2 py-2 overflow-y-auto min-h-0">
          <Tooltip>
            <TooltipTrigger asChild>
              <button
                aria-label="Home"
                onClick={() => { setLiveFocus(false); router.push('/'); }}
                className={`p-2 rounded-lg transition-colors duration-150 ${isHomePage ? selection : 'hover:bg-gray-100'
                  }`}
              >
                <Home className="w-5 h-5" />
              </button>
            </TooltipTrigger>
            <TooltipContent side="right">
              <p>Home</p>
            </TooltipContent>
          </Tooltip>

          <Tooltip>
            <TooltipTrigger asChild>
              <button
                onClick={recordingAction}
                aria-label={recordingLabel}
                title={isRecording ? recordingLabel : 'Start a new note without linking a calendar event'}
                className={`p-2 ${isRecording ? 'bg-red-600 hover:bg-red-700' : 'bg-gray-900 hover:bg-[#86133a]'} rounded-[10px] transition-colors duration-150`}
              >
                {isRecording ? (
                  <AudioLines className="w-5 h-5 text-white" />
                ) : (
                  <Mic className="w-5 h-5 text-white" />
                )}
              </button>
            </TooltipTrigger>
            <TooltipContent side="right">
              <p>{recordingLabel}</p>
            </TooltipContent>
          </Tooltip>

          {betaFeatures.importAndRetranscribe && (
            <Tooltip>
              <TooltipTrigger asChild>
                <button
                  aria-label="Import audio"
                onClick={() => openImportDialog()}
                  className="p-2 rounded-lg transition-colors duration-150 hover:bg-gray-100"
                >
                  <Upload className="w-5 h-5" />
                </button>
              </TooltipTrigger>
              <TooltipContent side="right">
                <p>Import Audio</p>
              </TooltipContent>
            </Tooltip>
          )}

          <Tooltip>
            <TooltipTrigger asChild>
              <button
                aria-label="Meeting notes"
                onClick={toggleCollapse}
                className={`p-2 rounded-lg transition-colors duration-150 ${isMeetingPage ? selection : 'hover:bg-gray-100'
                  }`}
              >
                <NotebookPen className="w-5 h-5" />
              </button>
            </TooltipTrigger>
            <TooltipContent side="right">
              <p>Meeting Notes</p>
            </TooltipContent>
          </Tooltip>

          <Tooltip>
            <TooltipTrigger asChild>
              <button
                aria-label="Settings"
                onClick={() => router.push('/settings')}
                className={`p-2 rounded-lg transition-colors duration-150 ${isSettingsPage ? selection : 'hover:bg-gray-100'
                  }`}
              >
                <Settings className="w-5 h-5" />
              </button>
            </TooltipTrigger>
            <TooltipContent side="right">
              <p>Settings</p>
            </TooltipContent>
          </Tooltip>

        </div>
      </TooltipProvider>
    );
  };

  // Folder filter: which meetings belong to which folder.
  const [activeFolder, setActiveFolder] = useState<string | null>(null);
  const [folderOf, setFolderOf] = useState<Record<string, string>>({});
  useEffect(() => {
    const load = () =>
      meetingFolders()
        .then(rows => setFolderOf(Object.fromEntries(rows.map(r => [r.meeting_id, r.folder_id]))))
        .catch(() => {});
    load();
    window.addEventListener(FOLDERS_CHANGED, load);
    return () => window.removeEventListener(FOLDERS_CHANGED, load);
  }, []);

  const drag = useMergeDrag(
    ids => { setActionsFor(null); setMergeIds(ids); },
    async (id, folderId, name) => {
      setActionsFor(null);
      if (folderOf[id] === folderId) return;
      try {
        await setMeetingFolder(id, folderId);
        toast.success(`Filed in ${name}`);
      } catch {
        toast.error('Could not file this meeting. Try again.');
      }
    },
  );

  const folderCounts = React.useMemo(() => {
    const counts = new Map<string, number>();
    for (const meeting of meetings) {
      const folder = folderOf[meeting.id];
      if (folder) counts.set(folder, (counts.get(folder) ?? 0) + 1);
    }
    return counts;
  }, [meetings, folderOf]);

  // Meetings grouped by day: a small heading whenever the day changes.
  const dayLabel = (iso?: string): string | null => {
    if (!iso) return null;
    const d = new Date(iso);
    if (isNaN(d.getTime())) return null;
    const startOf = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
    const diffDays = Math.round((startOf(new Date()) - startOf(d)) / 86_400_000);
    if (diffDays === 0) return 'Today';
    if (diffDays === 1) return 'Yesterday';
    return d.toLocaleDateString(undefined, { weekday: 'short', month: 'short', day: 'numeric' });
  };

  const timeLabel = (iso?: string): string | null => {
    if (!iso) return null;
    const d = new Date(iso);
    return isNaN(d.getTime()) ? null : d.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
  };

  const renderChildren = (parent: SidebarItem) => {
    const group = parent.id === 'meetings';
    let lastDay: string | null = null;
    const visible = (parent.children ?? []).filter(
      c => parent.id !== 'meetings' || !activeFolder || folderOf[c.id] === activeFolder
    );
    return visible.map(child => {
      const day = group ? dayLabel(child.createdAt) : null;
      const header = day && day !== lastDay ? (
        <div key={`day-${child.id}`} className="px-2 pt-3 pb-1 text-xs font-semibold uppercase tracking-wide text-gray-500">
          {day}
        </div>
      ) : null;
      if (day) lastDay = day;
      return [header, renderItem(child)];
    });
  };

  const openMeeting = ({ id, title }: CurrentMeeting) => {
    setCurrentMeeting({ id, title });
    const path = id.startsWith('intro-call') ? '/' :
      id.includes('-') ? `/meeting-details?id=${id}` : `/notes/${id}`;
    router.push(path);
  };

  const renderItem = (item: SidebarItem) => {
    const active = pathname === '/meeting-details' && currentMeeting?.id === item.id;
    const editable = item.id.includes('-') && !item.id.startsWith('intro-call');
    const expanded = actionsFor === item.id;
    const time = timeLabel(item.createdAt);
    return (
      <div key={item.id}
        data-merge-note={editable && !isRecording ? item.id : undefined}
        onBlur={e => {
          if (expanded && e.relatedTarget && !e.currentTarget.contains(e.relatedTarget)) setActionsFor(null);
        }}
        onKeyDown={e => {
          if (expanded && e.key === 'Escape') {
            e.currentTarget.querySelector<HTMLButtonElement>('[aria-expanded]')?.focus();
            setActionsFor(null);
          }
        }}
        className={`group my-0.5 rounded-[10px] ${drag.target === item.id ? 'ring-2 ring-ring bg-ring/10' : ''} transition-colors duration-150 motion-reduce:transition-none ${active ? selection : 'text-gray-800 hover:bg-stone-100 focus-within:bg-stone-100'}`}>
        <div className="flex items-start">
          <button type="button" {...drag.handlers(item.id, editable, editable && !isRecording)} title={item.title} aria-current={active ? 'page' : undefined}
            className="flex select-none min-w-0 flex-1 items-start gap-2 rounded-[10px] px-2 py-2 text-left"
            onClick={() => { setActionsFor(null); openMeeting(item); }}>
            <FileText aria-hidden className="mt-0.5 h-4 w-4 shrink-0 opacity-70" />
            <span className="min-w-0">
              <span className={`line-clamp-2 break-words text-sm leading-snug ${active ? 'font-semibold' : ''}`}>{item.title}</span>
              {time && <span className="mt-0.5 block font-mono text-[11px] tabular-nums text-gray-500">{time}</span>}
            </span>
          </button>
          {editable && (
            <button type="button" aria-label={`Actions for ${item.title}`} aria-expanded={expanded}
              onClick={() => setActionsFor(expanded ? null : item.id)}
              className="mr-1 mt-1 grid h-7 w-7 shrink-0 place-items-center rounded-md text-gray-600 hover:bg-white opacity-60 group-focus-within:opacity-100 group-hover:opacity-100 aria-expanded:opacity-100">
              <Ellipsis aria-hidden className="h-4 w-4" />
            </button>
          )}
        </div>
        {expanded && (
          <div className="grid gap-0.5 px-2 pb-2 pl-7 text-xs">
            <FolderChip meetingId={item.id} onFiled={() => setActionsFor(null)} />
            <button type="button" disabled={isRecording || meetings.length < 2}
              title={isRecording ? 'Wait until the recording has saved' : 'Combine saved notes and transcripts'}
              className="flex items-center gap-1 rounded-md p-1.5 hover:bg-white disabled:opacity-50"
              onClick={() => { setActionsFor(null); setMergeIds([item.id]); }}>
              <Merge className="h-3.5 w-3.5" />Merge meetings…
            </button>
            <button type="button" className="flex items-center gap-1 rounded-md p-1.5 hover:bg-white"
              onClick={() => { setActionsFor(null); handleEditStart(item.id, item.title); }}>
              <Pencil className="h-3.5 w-3.5" />Rename
            </button>
            <button type="button" className="flex items-center gap-1 rounded-md p-1.5 text-red-700 hover:bg-red-50"
              onClick={() => { setActionsFor(null); setDeleteModalState({ isOpen: true, itemId: item.id }); }}>
              <Trash2 className="h-3.5 w-3.5" />Delete
            </button>
          </div>
        )}
      </div>
    );
  };

  return (
    <div className="fixed top-0 left-0 h-screen z-40">
      <div
        className={`h-screen overflow-hidden bg-[#f3f2ed] dark:bg-[#1f242d] border-r border-stone-200 flex flex-col text-gray-700 motion-safe:transition-[width] duration-150 ease-out ${isCollapsed ? 'w-16' : 'w-64'
          }`}
      >
        <div role="group" aria-label="Sidebar controls" className={`flex min-h-11 shrink-0 items-center gap-0.5 border-b border-stone-100 py-2 ${isCollapsed ? 'flex-wrap px-0.5' : 'px-3'}`}>
          <button
            type="button"
            onClick={toggleCollapse}
            className="grid h-8 w-7 shrink-0 place-items-center rounded-md text-gray-600 hover:bg-stone-100 hover:text-gray-900 focus-visible:outline focus-visible:outline-2 focus-visible:outline-stone-500"
            aria-label={isCollapsed ? 'Show sidebar' : 'Hide sidebar'}
            title={isCollapsed ? 'Show sidebar' : 'Hide sidebar'}
            aria-expanded={!isCollapsed}
            aria-controls="sidebar-navigation"
          >
            {isCollapsed ? <PanelLeftOpen className="h-4 w-4" aria-hidden /> : <PanelLeftClose className="h-4 w-4" aria-hidden />}
          </button>
          <SidebarMeetingSearch onSelect={openMeeting} />
          <SidebarUpdateBadge collapsed={isCollapsed} />
        </div>

        {/* Main content - scrollable area */}
        <div id="sidebar-navigation" className="flex-1 flex flex-col min-h-0">
          {!isCollapsed && (
            <button type="button" aria-current={isHomePage ? 'page' : undefined}
              onClick={() => { setLiveFocus(false); router.push('/'); }}
              className={`mx-3 mt-2 flex h-9 shrink-0 items-center gap-2 rounded-[10px] px-2 text-sm font-semibold ${isHomePage ? selection : 'hover:bg-stone-100'}`}>
              <Home aria-hidden className="h-4 w-4" /> Home
            </button>
          )}
          <div className="flex flex-1 flex-col min-h-0">
            {renderCollapsedIcons()}
            {!isCollapsed && (
              <h2 className="mx-3 mt-3 flex h-9 shrink-0 items-center gap-2 px-2 text-sm font-semibold text-gray-900">
                <NotebookPen aria-hidden className="h-4 w-4" /> Meeting notes
              </h2>
            )}
            {!isCollapsed && <FolderBar folderTarget={drag.folderTarget} overFolders={drag.overFolders} active={activeFolder} onChange={setActiveFolder} counts={folderCounts} total={meetings.length} />}

            {/* Scrollable meeting items */}
            {!isCollapsed && (
              <div key={activeFolder ?? 'all'} className="flex-1 overflow-y-auto custom-scrollbar min-h-0">
                {activeFolder && !folderCounts.has(activeFolder) && (
                  <p className="px-5 py-3 text-xs text-gray-500">No notes in this folder yet.</p>
                )}
                {sidebarItems
                  .filter(item => item.type === 'folder' && item.children)
                  .map(item => (
                    <div key={`${item.id}-children`} className="mx-3">
                      {renderChildren(item)}
                    </div>
                  ))}
              </div>
            )}
          </div>
        </div>

        <footer className="shrink-0 border-t border-stone-200 p-2">
          {!isCollapsed && (
            <>
              <button
                onClick={recordingAction}
                aria-label={recordingLabel}
                title={isRecording ? recordingLabel : 'Start a new note without linking a calendar event'}
                className={`w-full flex items-center justify-center gap-2 px-3 py-2.5 text-sm font-medium rounded-xl transition-colors ${isRecording ? 'bg-red-50 text-red-700 hover:bg-red-100' : 'bg-gray-900 text-white hover:bg-[#86133a]'}`}
              >
                {isRecording ? (
                  <>
                    <span className="h-2 w-2 rounded-full bg-red-500 motion-safe:animate-pulse" aria-hidden />
                    <span>Return to live note</span>
                  </>
                ) : (
                  <>
                    <Mic className="w-4 h-4" />
                    <span>Start transcribing</span>
                  </>
                )}
              </button>

              <div className="mt-1.5 flex items-center justify-center gap-1">
                {betaFeatures.importAndRetranscribe && (
                  <button
                    onClick={() => openImportDialog()}
                    className="flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs text-gray-600 hover:bg-gray-100"
                    title="Import audio"
                    aria-label="Import audio"
                  >
                    <Upload className="w-4 h-4" />
                    Import
                  </button>
                )}
                <button
                  onClick={() => router.push('/settings')}
                  className="flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs text-gray-600 hover:bg-gray-100"
                  title="Settings"
                  aria-label="Settings"
                >
                  <Settings className="w-4 h-4" />
                  Settings
                </button>
              </div>
            </>
          )}
          <div className={`flex items-center ${isCollapsed ? 'flex-col gap-1 p-1' : 'gap-1 px-2 pb-0.5 pt-1.5'}`}>
            <Image src="/icon_32x32@2x.png" alt="Graphite" width={20} height={20} className="rounded-md" />
            <FeedbackLink collapsed={isCollapsed} />
            {!isCollapsed && appVersion && <ReleaseNotes version={appVersion} />}
          </div>
        </footer>
      </div>

      {mergeIds && <MergeMeetingsDialog meetings={meetings} initial={mergeIds} recording={isRecording}
        close={() => setMergeIds(null)}
        onMerged={note => {
          setMergeIds(null);
          setActiveFolder(null);
          setCurrentMeeting(note);
          void refetchMeetings();
          router.push(`/meeting-details?id=${encodeURIComponent(note.id)}`);
        }} />}

      {/* Confirmation Modal for Delete */}
      <ConfirmationModal
        isOpen={deleteModalState.isOpen}
        text="Are you sure you want to delete this meeting? This action cannot be undone."
        onConfirm={handleDeleteConfirm}
        onCancel={() => setDeleteModalState({ isOpen: false, itemId: null })}
      />

      {/* Edit Meeting Title Modal */}
      <Dialog open={editModalState.isOpen} onOpenChange={(open) => {
        if (!open) handleEditCancel();
      }}>
        <DialogContent className="sm:max-w-[425px]">
          <VisuallyHidden>
            <DialogTitle>Edit Meeting Title</DialogTitle>
          </VisuallyHidden>
          <div className="py-4">
            <h3 className="text-lg font-semibold mb-4">Edit Meeting Title</h3>
            <div className="space-y-4">
              <div>
                <label htmlFor="meeting-title" className="block text-sm font-medium text-gray-700 mb-2">
                  Meeting Title
                </label>
                <input
                  id="meeting-title"
                  type="text"
                  value={editingTitle}
                  onChange={(e) => setEditingTitle(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') {
                      handleEditConfirm();
                    } else if (e.key === 'Escape') {
                      handleEditCancel();
                    }
                  }}
                  className="w-full px-3 py-2 border border-gray-300 rounded-md focus:outline-none focus:ring-2 focus:ring-blue-500 focus:border-transparent"
                  placeholder="Enter meeting title"
                  autoFocus
                />
              </div>
            </div>
          </div>
          <DialogFooter>
            <button
              onClick={handleEditCancel}
              className="px-4 py-2 text-sm font-medium text-gray-700 bg-gray-100 hover:bg-gray-200 rounded-md transition-colors"
            >
              Cancel
            </button>
            <button
              onClick={handleEditConfirm}
              className="px-4 py-2 text-sm font-medium text-white bg-blue-600 hover:bg-blue-700 rounded-md transition-colors"
            >
              Save
            </button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
};

export default Sidebar;

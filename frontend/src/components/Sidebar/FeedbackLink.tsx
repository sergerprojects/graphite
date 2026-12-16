'use client';

import { MessageSquarePlus } from 'lucide-react';
import { openExternal } from '@/lib/chat';

export function FeedbackLink({ collapsed }: { collapsed: boolean }) {
  const url = process.env.NEXT_PUBLIC_GRAPHITE_FEEDBACK_URL?.trim();
  if (!url || !/^https:\/\/salesforce\.enterprise\.slack\.com\/archives\/C[A-Z0-9]{8,15}\/?$/.test(url)) return null;
  return (
    <button
      type="button"
      aria-label="Feedback in Slack"
      title="Open feedback channel in Slack"
      onClick={() => void openExternal(url)}
      className={`flex items-center justify-center gap-1.5 rounded-lg text-xs text-gray-600 hover:bg-gray-100 focus-visible:outline focus-visible:outline-2 focus-visible:outline-stone-500 ${collapsed ? 'h-9 w-9' : 'px-2 py-1.5'}`}
    >
      <MessageSquarePlus aria-hidden className="h-4 w-4" />
      {!collapsed && 'Feedback'}
    </button>
  );
}

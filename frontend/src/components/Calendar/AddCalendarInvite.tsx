'use client';

import { useState, type FormEvent } from 'react';
import { CalendarPlus } from 'lucide-react';
import { toast } from 'sonner';
import { addCalendarInvite } from '@/lib/calendar';
import {
  Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger,
} from '@/components/ui/dialog';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';

interface Props {
  onAdded: () => void;
}

export function AddCalendarInvite({ onAdded }: Props) {
  const [open, setOpen] = useState(false);
  const [link, setLink] = useState('');
  const [pending, setPending] = useState(false);
  const [error, setError] = useState('');

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const url = link.trim();
    if (!url || pending) return;
    setPending(true);
    setError('');
    try {
      await addCalendarInvite(url);
      setOpen(false);
      setLink('');
      onAdded();
      toast.success('Calendar invite added.');
    } catch (cause) {
      setError(typeof cause === 'string' ? cause : 'Could not open this calendar invite. Try again.');
    } finally {
      setPending(false);
    }
  }

  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger asChild>
        <button
          type="button"
          className="inline-flex items-center gap-1 rounded-full border border-gray-200 bg-white px-2.5 py-1 text-gray-700 hover:bg-gray-50"
        >
          <CalendarPlus aria-hidden="true" className="h-3 w-3" />
          Add invite
        </button>
      </DialogTrigger>
      <DialogContent className="max-w-sm rounded-xl">
        <DialogHeader>
          <DialogTitle>Add Google Calendar invite</DialogTitle>
          <DialogDescription>
            Paste the link to the event from Google Calendar. Google may ask you to approve access first.
          </DialogDescription>
        </DialogHeader>
        <form onSubmit={submit} className="space-y-3">
          <label htmlFor="calendar-invite-url" className="block text-sm font-medium">Event link</label>
          <Input
            id="calendar-invite-url"
            type="url"
            autoComplete="off"
            value={link}
            onChange={event => { setLink(event.target.value); setError(''); }}
            disabled={pending}
            required
            placeholder="https://calendar.google.com/…"
          />
          {error && <p role="alert" className="text-sm text-red-700">{error}</p>}
          <Button type="submit" disabled={!link.trim() || pending}>
            {pending ? 'Looking up invite…' : 'Add invite'}
          </Button>
        </form>
      </DialogContent>
    </Dialog>
  );
}

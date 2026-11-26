import React, { useState, useEffect, RefObject } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { Loader2, Send } from 'lucide-react';
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from '@/components/ui/dialog';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Textarea } from '@/components/ui/textarea';
import { Summary, CalendarAttendee } from '@/types';
import { BlockNoteSummaryViewRef } from '@/components/AISummary/BlockNoteSummaryView';
import { getSummaryMarkdown } from '@/lib/summary-markdown';

interface SendSummaryDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  meeting: { id: string; title: string; calendar_attendees?: string };
  aiSummary: Summary | null;
  blockNoteSummaryRef: RefObject<BlockNoteSummaryViewRef>;
}

export function SendSummaryDialog({
  open,
  onOpenChange,
  meeting,
  aiSummary,
  blockNoteSummaryRef,
}: SendSummaryDialogProps) {
  const [recipients, setRecipients] = useState('');
  const [subject, setSubject] = useState('');
  const [body, setBody] = useState('');
  const [loadingBody, setLoadingBody] = useState(false);
  const [sending, setSending] = useState(false);

  useEffect(() => {
    if (!open) return;

    setSubject(`Meeting Summary: ${meeting.title}`);

    let attendeeEmails: string[] = [];
    try {
      const attendees: CalendarAttendee[] = meeting.calendar_attendees
        ? JSON.parse(meeting.calendar_attendees)
        : [];
      attendeeEmails = attendees.map(a => a.email).filter(Boolean);
    } catch {
      attendeeEmails = [];
    }
    setRecipients(attendeeEmails.join(', '));

    setLoadingBody(true);
    getSummaryMarkdown(aiSummary, blockNoteSummaryRef)
      .then(setBody)
      .finally(() => setLoadingBody(false));
    // Only re-derive when the dialog opens for a (possibly different) meeting/summary —
    // not on every keystroke while the user is editing the fields below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, meeting.id]);

  const handleSend = async () => {
    const recipientList = recipients
      .split(',')
      .map(r => r.trim())
      .filter(Boolean);

    if (recipientList.length === 0) {
      toast.error('Add at least one recipient email');
      return;
    }
    if (!body.trim()) {
      toast.error('Summary is empty — nothing to send');
      return;
    }

    setSending(true);
    try {
      await invoke('send_meeting_summary_email', {
        recipients: recipientList,
        subject,
        body,
      });
      toast.success(`Summary sent to ${recipientList.length} recipient${recipientList.length === 1 ? '' : 's'}`);
      onOpenChange(false);
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      if (message.toLowerCase().includes('reconnect')) {
        toast.error('Reconnect Google Calendar required', {
          description: 'Go to Settings → Calendar and reconnect to grant email-sending permission.',
        });
      } else {
        toast.error('Failed to send summary', { description: message });
      }
    } finally {
      setSending(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-2xl">
        <DialogHeader>
          <DialogTitle>Send Summary to Attendees</DialogTitle>
          <DialogDescription>
            Sent from your connected Google account. Review before sending — plain text only,
            markdown formatting won&apos;t render in the recipient&apos;s email client.
          </DialogDescription>
        </DialogHeader>

        <div className="space-y-3">
          <div className="space-y-1">
            <label className="text-sm font-medium text-gray-700">Recipients (comma-separated)</label>
            <Input
              value={recipients}
              onChange={(e) => setRecipients(e.target.value)}
              placeholder="alice@example.com, bob@example.com"
              disabled={sending}
            />
          </div>

          <div className="space-y-1">
            <label className="text-sm font-medium text-gray-700">Subject</label>
            <Input value={subject} onChange={(e) => setSubject(e.target.value)} disabled={sending} />
          </div>

          <div className="space-y-1">
            <label className="text-sm font-medium text-gray-700">Body</label>
            {loadingBody ? (
              <div className="flex items-center gap-2 text-sm text-gray-500 py-4">
                <Loader2 className="w-4 h-4 animate-spin" /> Loading summary...
              </div>
            ) : (
              <Textarea
                value={body}
                onChange={(e) => setBody(e.target.value)}
                rows={12}
                disabled={sending}
                className="font-mono text-sm"
              />
            )}
          </div>
        </div>

        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)} disabled={sending}>
            Cancel
          </Button>
          <Button onClick={handleSend} disabled={sending || loadingBody}>
            {sending ? (
              <>
                <Loader2 className="w-4 h-4 animate-spin" /> Sending...
              </>
            ) : (
              <>
                <Send className="w-4 h-4" /> Send
              </>
            )}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

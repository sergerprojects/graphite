'use client';

import { Monitor, Moon, Sun } from 'lucide-react';
import { toast } from 'sonner';
import { saveAppearance, useAppearance } from '@/lib/appearance';

const choices = [
  { value: 'system', label: 'System', Icon: Monitor },
  { value: 'light', label: 'Light', Icon: Sun },
  { value: 'dark', label: 'Dark', Icon: Moon },
] as const;

export function AppearanceSettings() {
  const preference = useAppearance();
  return (
    <fieldset className="min-w-0 space-y-3">
      <legend className="text-lg font-semibold">Appearance</legend>
      <div className="grid max-w-md grid-cols-3 gap-1 rounded-xl border bg-muted p-1">
        {choices.map(({ value, label, Icon }) => (
          <label key={value} className="relative cursor-pointer">
            <input className="peer sr-only" type="radio" name="appearance" value={value}
              checked={preference === value}
              onChange={() => {
                try { saveAppearance(value); }
                catch { toast.error('Couldn’t save the appearance setting.'); }
              }} />
            <span className="flex flex-wrap items-center justify-center gap-1.5 rounded-lg py-2 text-sm font-medium text-muted-foreground hover:text-foreground peer-checked:bg-card peer-checked:text-foreground peer-checked:shadow-sm peer-focus-visible:ring-2 peer-focus-visible:ring-ring">
              <Icon className="h-4 w-4" aria-hidden />{label}
            </span>
          </label>
        ))}
      </div>
      <p className="text-sm text-muted-foreground">System follows your computer’s appearance.</p>
    </fieldset>
  );
}

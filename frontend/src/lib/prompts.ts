/** Saved questions for the meeting chat ("recipes"). Stored on this Mac only. */
export interface SavedPrompt {
  id: string;
  label: string;
  question: string;
}

const KEY = 'graphite.chatPrompts.v1';

export const DEFAULT_PROMPTS: SavedPrompt[] = [
  { id: 'missed', label: 'What did I miss', question: 'What did I miss? Summarize the last few minutes in 3 bullets.' },
  { id: 'smart', label: 'Make me sound smart', question: 'Give me one sharp, well-grounded comment I could make right now, based on what has been said. One or two sentences.' },
  { id: 'questions', label: 'Suggest questions', question: 'Suggest 3 good questions I could ask next, based on what has been said.' },
  { id: 'whoswho', label: "Who's who", question: "Match each 'Speaker N' to an invitee using only what has been said (names used, who is addressed, roles). For each speaker give the name and the evidence in a few words, or 'unsure'. Do not guess." },
  { id: 'actions', label: 'Action items so far', question: 'List the action items and commitments mentioned so far, with who owns each.' },
];

export function isValidPrompt(p: unknown): p is SavedPrompt {
  const x = p as SavedPrompt;
  return !!x && typeof x.id === 'string' && typeof x.label === 'string' && typeof x.question === 'string'
    && x.label.trim() !== '' && x.question.trim() !== '';
}

// Older copies stored a full list. Infer edits and removals against the shipped
// defaults once, so a refreshed catalog cannot resurrect a deleted question.
const preferencesKey = 'graphite.chatPrompts.v2';
type Preferences = { hidden: string[]; custom: SavedPrompt[] };

function preferences(): Preferences {
  const current = window.localStorage.getItem(preferencesKey);
  if (current) {
    const prefs = JSON.parse(current);
    if (Array.isArray(prefs?.hidden) && Array.isArray(prefs?.custom) && prefs.custom.every(isValidPrompt)) return prefs;
  }
  const list = JSON.parse(window.localStorage.getItem(KEY) ?? 'null');
  return Array.isArray(list) && list.every(isValidPrompt)
    ? differences(list, DEFAULT_PROMPTS, []) : { hidden: [], custom: [] };
}

function differences(list: SavedPrompt[], defaults: SavedPrompt[], previous: string[]): Preferences {
  const ids = new Set(list.map(p => p.id));
  const hidden = [...new Set([...previous, ...defaults.map(p => p.id)])].filter(id => !ids.has(id));
  const custom = list.filter(p => !defaults.some(d => d.id === p.id && d.label === p.label && d.question === p.question));
  return { hidden, custom };
}

export function promptDefaults(updates: SavedPrompt[] = []): SavedPrompt[] {
  return Array.from(new Map([...DEFAULT_PROMPTS, ...updates].map(p => [p.id, p])).values());
}

export function loadPrompts(defaults = DEFAULT_PROMPTS): SavedPrompt[] {
  if (typeof window === 'undefined') return defaults;
  try {
    const { hidden, custom } = preferences();
    return promptDefaultsFromPreferences(defaults, hidden, custom);
  } catch {
    return defaults;
  }
}

function promptDefaultsFromPreferences(defaults: SavedPrompt[], hidden: string[], custom: SavedPrompt[]) {
  const merged = new Map(defaults.filter(p => !hidden.includes(p.id)).map(p => [p.id, p]));
  for (const item of custom) merged.set(item.id, item);
  return Array.from(merged.values());
}

export function savePrompts(list: SavedPrompt[], defaults = DEFAULT_PROMPTS): void {
  let hidden: string[] = [];
  try { hidden = preferences().hidden; } catch { /* Replace corrupt preferences on edit. */ }
  window.localStorage.setItem(preferencesKey, JSON.stringify(differences(list.filter(isValidPrompt), defaults, hidden)));
  window.dispatchEvent(new Event('graphite-prompts-changed'));
}

export function resetPrompts(): void {
  window.localStorage.removeItem(preferencesKey);
  window.localStorage.removeItem(KEY);
  window.dispatchEvent(new Event('graphite-prompts-changed'));
}

export function newPromptId(): string {
  return `p${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
}

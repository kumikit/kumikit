import type { Question, QuestionAnswer } from '@kumikit/protocol';
import type { TokenName } from './generated';
import type { FormFieldSchema, FormSchema, FormValues } from './index';

/** `var(--kk-…)` for a token: `surface.panel` → `var(--kk-surface-panel)`. */
export function tokenVar(name: TokenName): string {
  return `var(--kk-${name.replaceAll('.', '-')})`;
}

/** Whether a key event belongs to an IME composition; Enter and Escape handlers in text
 * inputs must ignore those (AGENTS.md). */
export function isComposing(event: KeyboardEvent): boolean {
  return event.isComposing || event.keyCode === 229;
}

/** Maps ADR 0047 `Question` records 1-to-1 into an ADR 0052 §7 JSON Schema form. */
export function questionsToForm(questions: readonly Question[]): FormSchema {
  const properties: Record<string, FormFieldSchema> = {};
  const required: string[] = [];
  for (const q of questions) {
    required.push(q.id);
    const meta: { title?: string; description?: string } = { description: q.question };
    if (q.header !== undefined) meta.title = q.header;
    const oneOf = q.options.map((o) =>
      o.description !== undefined ? { const: o.label, description: o.description } : { const: o.label },
    );
    if (q.options.length === 0 && !q.multiSelect) {
      properties[q.id] = { type: 'string', ...meta };
    } else if (q.multiSelect) {
      properties[q.id] = {
        type: 'array',
        uniqueItems: true,
        items: { oneOf },
        ...(q.allowOther ? { 'x-other': true } : {}),
        ...meta,
      };
    } else {
      properties[q.id] = {
        type: 'string',
        oneOf,
        ...(q.allowOther ? { 'x-other': true } : {}),
        ...meta,
      };
    }
  }
  return { type: 'object', properties, required };
}

/** Converts form values back into ADR 0047 `QuestionAnswer` records. */
export function formValuesToAnswers(questions: readonly Question[], values: FormValues): QuestionAnswer[] {
  return questions.map((q) => {
    const raw = values[q.id];
    const list = Array.isArray(raw) ? raw.map(String) : typeof raw === 'string' && raw !== '' ? [raw] : [];
    return { question: q.id, values: list };
  });
}

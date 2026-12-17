<!-- Shared JSON Schema form renderer (ADR 0052 §7). Used by ConfirmDialog and exposed
     through @kumikit/ui-sdk (`ctx.ui.renderForm`) so UI plugins like ui-chat share the
     exact same form UI without duplicating rendering code. -->
<script lang="ts">
  import {
    isComposing,
    type FormChoiceOption,
    type FormFieldSchema,
    type FormSchema,
    type FormValue,
    type FormValues,
  } from '@kumikit/ui-sdk';
  import { untrack } from 'svelte';
  import { renderMarkdown } from '../declarative/markdown';

  type SingleChoiceField = Extract<FormFieldSchema, { type: 'string'; oneOf: FormChoiceOption[] }>;
  type TextField = Extract<FormFieldSchema, { type: 'string'; oneOf?: undefined }>;

  function isSingleChoice(f: FormFieldSchema): f is SingleChoiceField {
    return f.type === 'string' && Array.isArray(f.oneOf);
  }

  function isTextField(f: FormFieldSchema): f is TextField {
    return f.type === 'string' && !Array.isArray(f.oneOf);
  }

  let {
    schema,
    idPrefix = 'kk-form',
    submitLabel = 'Submit',
    cancelLabel,
    cancelTone = 'default',
    hideActions = false,
    onChange,
    onSubmit,
    onCancel,
  }: {
    schema: FormSchema;
    idPrefix?: string;
    submitLabel?: string;
    cancelLabel?: string | undefined;
    cancelTone?: 'danger' | 'default';
    hideActions?: boolean;
    onChange?: ((values: FormValues, valid: boolean) => void) | undefined;
    onSubmit?: ((values: FormValues) => void) | undefined;
    onCancel?: (() => void) | undefined;
  } = $props();

  const encoder = new TextEncoder();
  const MAX_TEXT = 4096;

  const entries = $derived(Object.entries(schema.properties ?? {}));
  const requiredSet = $derived(
    new Set<string>(schema.required !== undefined ? schema.required : Object.keys(schema.properties ?? {})),
  );

  let singleChoice = $state<Record<string, string>>({});
  let singleOther = $state<Record<string, boolean>>({});
  let multiChoices = $state<Record<string, string[]>>({});
  let textInput = $state<Record<string, string>>({});
  let boolInput = $state<Record<string, boolean>>({});
  let sent = $state<'submit' | 'cancel' | undefined>();

  // Initialize field state from schema defaults whenever `schema` changes.
  $effect(() => {
    const props = schema.properties ?? {};
    const nextSingle: Record<string, string> = {};
    const nextSingleOther: Record<string, boolean> = {};
    const nextMulti: Record<string, string[]> = {};
    const nextText: Record<string, string> = {};
    const nextBool: Record<string, boolean> = {};

    for (const [key, field] of Object.entries(props)) {
      if (field.type === 'boolean') {
        nextBool[key] = typeof field.default === 'boolean' ? field.default : false;
      } else if (field.type === 'array') {
        const opts = new Set(field.items.oneOf.map((o) => o.const));
        const def = Array.isArray(field.default) ? field.default : [];
        const picked: string[] = [];
        let written = '';
        for (const v of def) {
          if (opts.has(v)) picked.push(v);
          else if (!written) written = v;
        }
        nextMulti[key] = picked;
        if (written) nextText[key] = written;
      } else if (isSingleChoice(field)) {
        const opts = new Set(field.oneOf.map((o) => o.const));
        if (typeof field.default === 'string' && field.default !== '') {
          if (opts.has(field.default)) {
            nextSingle[key] = field.default;
            nextSingleOther[key] = false;
          } else if (field['x-other']) {
            nextSingleOther[key] = true;
            nextText[key] = field.default;
          }
        }
      } else if (isTextField(field)) {
        nextText[key] = typeof field.default === 'string' ? field.default : '';
      }
    }

    untrack(() => {
      singleChoice = nextSingle;
      singleOther = nextSingleOther;
      multiChoices = nextMulti;
      textInput = nextText;
      boolInput = nextBool;
      sent = undefined;
    });
  });

  function valueFor(key: string, field: FormFieldSchema): FormValue | undefined {
    if (field.type === 'boolean') {
      return Boolean(boolInput[key]);
    }
    if (field.type === 'array') {
      const chosen = multiChoices[key] ?? [];
      const ordered = field.items.oneOf.map((o) => o.const).filter((l) => chosen.includes(l));
      if (field['x-other']) {
        const text = (textInput[key] ?? '').trim();
        if (text && !ordered.includes(text)) ordered.push(text);
      }
      return ordered;
    }
    if (isSingleChoice(field)) {
      if (field.oneOf.length === 0 || singleOther[key]) {
        const text = (textInput[key] ?? '').trim();
        return text ? text : undefined;
      }
      const picked = singleChoice[key];
      return picked ? picked : undefined;
    }
    const raw = textInput[key] ?? '';
    return raw.trim() !== '' ? raw.trim() : undefined;
  }

  function fieldValid(key: string, field: FormFieldSchema): boolean {
    const req = requiredSet.has(key);
    const val = valueFor(key, field);
    if (field.type === 'boolean') {
      return typeof val === 'boolean';
    }
    if (field.type === 'array') {
      const arr = Array.isArray(val) ? val : [];
      if (req && arr.length === 0) return false;
      return arr.every((s) => encoder.encode(s).length <= MAX_TEXT);
    }
    if (isSingleChoice(field)) {
      if (typeof val !== 'string' || val.trim() === '') return !req;
      return encoder.encode(val).length <= MAX_TEXT;
    }
    const maxLen = isTextField(field) && field.maxLength !== undefined ? field.maxLength : MAX_TEXT;
    if (typeof val !== 'string' || val.trim() === '') return !req;
    return encoder.encode(val).length <= maxLen;
  }

  const currentValues = $derived.by<FormValues>(() => {
    const out: FormValues = {};
    for (const [key, field] of entries) {
      const val = valueFor(key, field);
      if (val !== undefined) {
        if (Array.isArray(val) && val.length === 0 && !requiredSet.has(key)) continue;
        out[key] = val;
      }
    }
    return out;
  });

  const canSubmit = $derived(entries.length > 0 && entries.every(([k, f]) => fieldValid(k, f)));

  $effect(() => {
    onChange?.(currentValues, canSubmit);
  });

  export function getValues(): FormValues {
    return currentValues;
  }

  export function isValid(): boolean {
    return canSubmit;
  }

  function chooseSingle(key: string, label: string) {
    singleOther = { ...singleOther, [key]: false };
    singleChoice = { ...singleChoice, [key]: label };
  }

  function chooseSingleOther(key: string) {
    singleOther = { ...singleOther, [key]: true };
  }

  function toggleMulti(key: string, label: string, checked: boolean) {
    const current = multiChoices[key] ?? [];
    const next = checked
      ? current.includes(label)
        ? current
        : [...current, label]
      : current.filter((x) => x !== label);
    multiChoices = { ...multiChoices, [key]: next };
  }

  function setText(key: string, field: FormFieldSchema, value: string) {
    textInput = { ...textInput, [key]: value };
    if (field.type === 'string' && Array.isArray(field.oneOf) && field.oneOf.length > 0) {
      singleOther = { ...singleOther, [key]: true };
    }
  }

  function onInputKeydown(e: KeyboardEvent) {
    if (e.key === 'Enter' && isComposing(e)) {
      e.preventDefault();
    }
  }

  function handleSubmit(e: SubmitEvent) {
    e.preventDefault();
    if (!canSubmit) return;
    sent = 'submit';
    onSubmit?.(currentValues);
  }

  function handleCancel() {
    sent = 'cancel';
    onCancel?.();
  }

  function markdownAction(el: HTMLElement, text: string) {
    renderMarkdown(el, text);
    return {
      update(next: string) {
        renderMarkdown(el, next);
      },
    };
  }
</script>

<form class="kk-form" onsubmit={handleSubmit}>
  {#if schema.description}
    <div class="kk-form-description" use:markdownAction={schema.description}></div>
  {/if}

  {#each entries as [key, field] (key)}
    <fieldset class="kk-form-group">
      <legend class="kk-form-legend">
        {#if field.title && field.description}
          <span class="kk-form-header">{field.title}</span>
          <span class="kk-form-text">{field.description}</span>
        {:else if field.description}
          <span class="kk-form-text">{field.description}</span>
        {:else}
          <span class="kk-form-text">{field.title ?? key}</span>
        {/if}
      </legend>

      {#if field.type === 'boolean'}
        <div class="kk-form-options">
          <label class="kk-form-option" class:selected={Boolean(boolInput[key])}>
            <input
              type="checkbox"
              checked={Boolean(boolInput[key])}
              onchange={(e) => {
                boolInput = { ...boolInput, [key]: e.currentTarget.checked };
              }}
            />
            <span class="kk-form-option-body">
              <span class="kk-form-label">{field.title ?? key}</span>
            </span>
          </label>
        </div>
      {:else if field.type === 'array'}
        {#if field.items.oneOf.length > 0}
          <div class="kk-form-options">
            {#each field.items.oneOf as opt (opt.const)}
              {@const checked = (multiChoices[key] ?? []).includes(opt.const)}
              <label class="kk-form-option" class:selected={checked}>
                <input
                  type="checkbox"
                  checked={checked}
                  onchange={(e) => toggleMulti(key, opt.const, e.currentTarget.checked)}
                />
                <span class="kk-form-option-body">
                  <span class="kk-form-label">{opt.const}</span>
                  {#if opt.description}<span class="kk-form-desc">{opt.description}</span>{/if}
                </span>
              </label>
            {/each}
          </div>
        {/if}
        {#if field['x-other']}
          <div class="kk-form-free">
            <input
              type="text"
              class="kk-form-input"
              aria-label={field.items.oneOf.length > 0
                ? `Other answer for ${field.title ?? field.description ?? key}`
                : (field.description ?? field.title ?? key)}
              placeholder={field.items.oneOf.length > 0 ? 'Other (optional)…' : 'Write your answer…'}
              value={textInput[key] ?? ''}
              oninput={(e) => setText(key, field, e.currentTarget.value)}
              onkeydown={onInputKeydown}
            />
          </div>
        {/if}
      {:else if isSingleChoice(field)}
        {#if field.oneOf.length > 0}
          <div class="kk-form-options">
            {#each field.oneOf as opt (opt.const)}
              {@const checked = !singleOther[key] && singleChoice[key] === opt.const}
              <label class="kk-form-option" class:selected={checked}>
                <input
                  type="radio"
                  name={`${idPrefix}-${key}`}
                  checked={checked}
                  onchange={() => chooseSingle(key, opt.const)}
                />
                <span class="kk-form-option-body">
                  <span class="kk-form-label">{opt.const}</span>
                  {#if opt.description}<span class="kk-form-desc">{opt.description}</span>{/if}
                </span>
              </label>
            {/each}
          </div>
        {/if}
        {#if field['x-other']}
          {#if field.oneOf.length > 0}
            {@const isOther = Boolean(singleOther[key])}
            <div class="kk-form-option kk-form-other" class:selected={isOther}>
              <label class="kk-form-other-radio">
                <input
                  type="radio"
                  name={`${idPrefix}-${key}`}
                  checked={isOther}
                  onchange={() => chooseSingleOther(key)}
                />
                <span class="kk-form-label">Other</span>
              </label>
              <input
                type="text"
                class="kk-form-input"
                aria-label={`Other answer for ${field.title ?? field.description ?? key}`}
                placeholder="Write your own answer…"
                value={textInput[key] ?? ''}
                onfocus={() => chooseSingleOther(key)}
                oninput={(e) => setText(key, field, e.currentTarget.value)}
                onkeydown={onInputKeydown}
              />
            </div>
          {:else}
            <div class="kk-form-free">
              <input
                type="text"
                class="kk-form-input"
                aria-label={field.description ?? field.title ?? key}
                placeholder="Write your answer…"
                value={textInput[key] ?? ''}
                oninput={(e) => setText(key, field, e.currentTarget.value)}
                onkeydown={onInputKeydown}
              />
            </div>
          {/if}
        {/if}
      {:else}
        <div class="kk-form-free">
          <input
            type="text"
            class="kk-form-input"
            aria-label={field.description ?? field.title ?? key}
            placeholder="Write your answer…"
            maxlength={isTextField(field) && field.maxLength !== undefined ? field.maxLength : undefined}
            value={textInput[key] ?? ''}
            oninput={(e) => setText(key, field, e.currentTarget.value)}
            onkeydown={onInputKeydown}
          />
        </div>
      {/if}
    </fieldset>
  {/each}

  {#if !hideActions}
    <div class="kk-form-actions" role="group" aria-label="Answer">
      <button type="submit" class="kk-button primary" disabled={!canSubmit} aria-pressed={sent === 'submit'}>
        {submitLabel}
      </button>
      {#if onCancel}
        <button
          type="button"
          class="kk-button"
          class:danger={cancelTone === 'danger'}
          onclick={handleCancel}
          aria-pressed={sent === 'cancel'}
        >
          {cancelLabel ?? 'Cancel'}
        </button>
      {/if}
    </div>
  {/if}
</form>

<style>
  .kk-form {
    display: flex;
    flex-direction: column;
    gap: 12px;
    margin-top: 10px;
  }
  .kk-form-description {
    font-size: var(--kk-font-size-small, small);
    color: var(--kk-text-secondary, CanvasText);
    line-height: var(--kk-line-height-body, 1.5);
  }
  .kk-form-description :global(p:first-child) {
    margin-top: 0;
  }
  .kk-form-description :global(p:last-child) {
    margin-bottom: 0;
  }
  .kk-form-group {
    margin: 0;
    padding: 0;
    border: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .kk-form-legend {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 6px;
    padding: 0;
    margin-bottom: 4px;
    font-weight: var(--kk-font-weight-strong, 600);
    color: var(--kk-text-primary, CanvasText);
  }
  .kk-form-header {
    padding: 1px 6px;
    border-radius: var(--kk-radius-small, 0);
    background: var(--kk-accent-tint, Highlight);
    color: var(--kk-accent, HighlightText);
    font-size: var(--kk-font-size-small, small);
  }
  .kk-form-options {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .kk-form-option {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    padding: 6px 8px;
    border: 1px solid var(--kk-border-subtle, CanvasText);
    border-radius: var(--kk-radius-small, 0);
    background: var(--kk-surface-card, Canvas);
    cursor: pointer;
  }
  .kk-form-option:hover {
    background: var(--kk-surface-hover, Canvas);
  }
  .kk-form-option.selected {
    border-color: var(--kk-accent, Highlight);
    background: var(--kk-surface-selected, Canvas);
  }
  .kk-form-option input[type='radio'],
  .kk-form-option input[type='checkbox'] {
    margin: 2px 0 0;
    flex-shrink: 0;
  }
  .kk-form-option-body {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .kk-form-label {
    color: var(--kk-text-primary, CanvasText);
    font-weight: var(--kk-font-weight-strong, 500);
  }
  .kk-form-desc {
    color: var(--kk-text-secondary, GrayText);
  }
  .kk-form-other {
    flex-direction: column;
    align-items: stretch;
    gap: 6px;
    cursor: default;
  }
  .kk-form-other-radio {
    display: flex;
    align-items: center;
    gap: 8px;
    cursor: pointer;
  }
  .kk-form-free {
    display: flex;
  }
  .kk-form-input {
    width: 100%;
    box-sizing: border-box;
    padding: 6px 8px;
    border: 1px solid var(--kk-border-subtle, CanvasText);
    border-radius: var(--kk-radius-small, 0);
    background: var(--kk-surface-input, Field);
    color: var(--kk-text-primary, FieldText);
    font: inherit;
  }
  .kk-form-input:focus {
    outline: 2px solid var(--kk-focus, Highlight);
    outline-offset: -1px;
  }
  .kk-form-actions {
    display: flex;
    gap: 6px;
    margin-top: 10px;
  }
</style>

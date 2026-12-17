<!-- Confirmation modal for destructive actions and plugin `events.ask` dialogs (ADR 0040, ADR 0052 §7). -->
<script lang="ts">
  import { isComposing, type FormSchema, type FormValues } from '@kumikit/ui-sdk';
  import type { Kernel } from '../app.svelte';
  import { trapFocus } from './dialog';
  import Form from './Form.svelte';

  let {
    kernel,
    title,
    message,
    detail,
    form,
    confirmLabel,
    tone = 'danger',
    onConfirm,
    onCancel,
  }: {
    kernel: Kernel;
    title: string;
    message: string;
    detail?: string | undefined;
    form?: FormSchema | undefined;
    confirmLabel: string;
    tone?: 'danger' | 'primary';
    onConfirm: (values?: FormValues) => Promise<void> | void;
    onCancel?: (() => void) | undefined;
  } = $props();

  let busy = $state(false);
  let formValues = $state<FormValues>({});
  let formValid = $state(false);
  let errorText = $state<string | undefined>();

  function close() {
    if (busy) return;
    // Read before closing: the props are gone once the dialog unmounts.
    const cancel = onCancel;
    kernel.dialog = undefined;
    cancel?.();
  }

  async function confirm(values?: FormValues) {
    if (busy) return;
    if (form && !formValid) return;
    busy = true;
    errorText = undefined;
    try {
      await onConfirm(form ? (values ?? formValues) : undefined);
      kernel.dialog = undefined;
    } catch (e) {
      // Leave the dialog open if validation fails so the user can fix it (ADR 0052 §7).
      errorText = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }

  function onKey(e: KeyboardEvent) {
    if (!isComposing(e) && e.key === 'Escape') {
      e.stopPropagation();
      close();
    }
  }
</script>

<div class="scrim" role="presentation" onclick={close}></div>
<div
  class="dialog"
  role="alertdialog"
  aria-modal="true"
  aria-labelledby="kk-confirm-title"
  aria-describedby="kk-confirm-msg"
  tabindex="-1"
  onkeydown={onKey}
  use:trapFocus
>
  <h2 id="kk-confirm-title">{title}</h2>
  <p id="kk-confirm-msg" class="msg">{message}</p>
  {#if detail}<p class="detail">{detail}</p>{/if}
  {#if form}
    <div class="form-wrap">
      <Form
        schema={form}
        idPrefix="kk-confirm-form"
        hideActions={true}
        onChange={(v, ok) => {
          formValues = v;
          formValid = ok;
        }}
        onSubmit={(v) => void confirm(v)}
      />
    </div>
  {/if}
  {#if errorText}<p class="error" role="alert">{errorText}</p>{/if}
  <div class="actions">
    <button type="button" class="kk-button" data-autofocus disabled={busy} onclick={close}>
      Cancel
    </button>
    <button
      type="button"
      class="kk-button"
      class:primary={tone === 'primary'}
      class:danger={tone === 'danger'}
      disabled={busy || (Boolean(form) && !formValid)}
      onclick={() => void confirm()}
    >
      {busy ? 'Working…' : confirmLabel}
    </button>
  </div>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 50;
    background: var(--kk-surface-overlay, Canvas);
    opacity: var(--kk-overlay-opacity, 0.6);
  }
  .dialog {
    position: fixed;
    top: 20vh;
    left: 50%;
    z-index: 51;
    width: min(440px, 92vw);
    max-height: 75vh;
    overflow: auto;
    transform: translateX(-50%);
    padding: 18px;
    border: 1px solid var(--kk-border-strong, CanvasText);
    border-radius: var(--kk-radius-large, 0);
    background: var(--kk-surface-raised, Canvas);
    box-shadow: var(--kk-shadow-overlay, none);
    display: grid;
    gap: 12px;
  }
  h2 {
    margin: 0;
    font-size: var(--kk-font-size-large, large);
    color: var(--kk-text-primary, CanvasText);
  }
  .msg {
    margin: 0;
    font-size: var(--kk-font-size-small, small);
    color: var(--kk-text-secondary, CanvasText);
    line-height: var(--kk-line-height-body, 1.5);
  }
  .detail {
    margin: 0;
    padding: 6px 8px;
    border-radius: var(--kk-radius-small, 0);
    background: var(--kk-surface-input, Canvas);
    color: var(--kk-text-primary, CanvasText);
    font-family: var(--kk-font-mono, monospace);
    font-size: var(--kk-font-size-small, small);
    overflow-wrap: anywhere;
    user-select: text;
  }
  .form-wrap {
    font-size: var(--kk-font-size-small, small);
  }
  .error {
    margin: 0;
    font-size: var(--kk-font-size-small, small);
    color: var(--kk-state-danger, CanvasText);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 4px;
  }
  .danger {
    color: var(--kk-state-danger, CanvasText);
    border-color: var(--kk-state-danger, CanvasText);
    font-weight: var(--kk-font-weight-strong, bold);
  }
  .danger:hover:not(:disabled) {
    background: var(--kk-surface-hover, ButtonFace);
  }
</style>

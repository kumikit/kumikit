<!-- An approval: the agent waits until it is answered here or on another client.
     Forms and structured questions are drawn by the UI kernel's shared form renderer
     (`ctx.ui.renderForm`, ADR 0052 §7). -->
<script lang="ts">
  import {
    formValuesToAnswers,
    questionsToForm,
    type FormHandle,
    type FormSchema,
    type FormValues,
    type PluginContext,
    type RendererProps,
    type TranscriptItem,
  } from '@kumikit/ui-sdk';

  let {
    ctx,
    item,
    run,
  }: {
    ctx?: PluginContext;
    item: Extract<TranscriptItem, { kind: 'approval' }>;
    run: RendererProps['run'];
  } = $props();

  let sent = $state<string | undefined>();

  const resolved = $derived(item.resolution);
  const questions = $derived(item.approval.questions ?? []);
  const explicitForm = $derived(item.approval.form as FormSchema | undefined);
  const formSchema = $derived<FormSchema | undefined>(
    explicitForm ?? (questions.length > 0 ? questionsToForm(questions) : undefined),
  );
  const hasForm = $derived(formSchema !== undefined);

  const showSummary = $derived.by(() => {
    if (!hasForm) return true;
    const summary = item.approval.summary.trim();
    if (summary === '') return false;
    if (questions.length === 1 && questions[0]!.question.trim() === summary) return false;
    return true;
  });

  const detailText = $derived.by(() => {
    if (hasForm) return undefined;
    const d = item.approval.detail;
    if (d === undefined || d === null) return undefined;
    return typeof d === 'string' ? d : JSON.stringify(d, null, 2);
  });

  const plainWords: Record<string, string> = {
    allow: 'Allowed',
    allow_always: 'Always allowed',
    deny: 'Denied',
    cancelled: 'Cancelled',
  };
  const questionWords: Record<string, string> = {
    allow: 'Answered',
    deny: 'Declined',
    cancelled: 'Cancelled',
  };

  function answer(decision: 'allow' | 'allow_always' | 'deny') {
    sent = decision;
    void run('approval.respond', { approval: item.approval.id, decision });
  }

  function submitForm(values: FormValues) {
    if (resolved) return;
    sent = 'allow';
    if (explicitForm) {
      void run('approval.respond', { approval: item.approval.id, decision: 'allow', values });
    } else {
      const answers = formValuesToAnswers(questions, values);
      void run('approval.respond', { approval: item.approval.id, decision: 'allow', answers });
    }
  }

  function formatValue(val: unknown): string {
    if (Array.isArray(val)) return val.map(String).join(', ');
    if (typeof val === 'boolean') return val ? 'Yes' : 'No';
    return val === undefined || val === null ? '' : String(val);
  }

  const resolvedRows = $derived.by<Array<{ label: string; value: string }>>(() => {
    if (resolved !== 'allow') return [];
    if (item.values && formSchema) {
      return Object.entries(formSchema.properties).map(([key, field]) => ({
        label: field.title ?? field.description ?? key,
        value: formatValue(item.values?.[key]),
      }));
    }
    if (item.answers && item.answers.length > 0) {
      return questions.map((q) => {
        const found = item.answers?.find((a) => a.question === q.id);
        return {
          label: q.header ?? q.question,
          value: found ? found.values.join(', ') : '',
        };
      });
    }
    return [];
  });

  let formHost = $state<HTMLElement | undefined>();

  $effect(() => {
    const el = formHost;
    const schema = formSchema;
    const render = ctx?.ui.renderForm;
    if (!el || !schema || resolved || !render) return;
    const handle: FormHandle = render(el, {
      schema,
      idPrefix: `kk-q-${item.approval.id}`,
      submitLabel: 'Submit',
      cancelLabel: 'Decline',
      cancelTone: 'danger',
      onSubmit: submitForm,
      onCancel: () => answer('deny'),
    });
    return () => handle.unmount();
  });
</script>

<section
  class="kk-approval"
  class:open={!resolved}
  data-approval-id={item.approval.id}
  aria-label={hasForm ? 'Questions' : 'Approval'}
>
  {#if hasForm}
    <p class="summary">
      <strong>{resolved ? questionWords[resolved] ?? resolved : 'Needs your answer'}{#if showSummary}:{/if}</strong>
      {#if showSummary} {item.approval.summary}{/if}
    </p>

    {#if !resolved}
      <div class="form-host" bind:this={formHost}></div>
    {:else if resolvedRows.length > 0}
      <dl class="q-answers">
        {#each resolvedRows as row (row.label)}
          <div class="q-answer-row">
            <dt>{row.label}</dt>
            <dd>{row.value}</dd>
          </div>
        {/each}
      </dl>
    {/if}
  {:else}
    <p class="summary"><strong>{resolved ? plainWords[resolved] ?? resolved : 'Needs your approval'}:</strong> {item.approval.summary}</p>
    {#if detailText}<pre>{detailText}</pre>{/if}
    {#if !resolved}
      <div class="actions" role="group" aria-label="Answer">
        <button type="button" class="kk-button primary" onclick={() => answer('allow')} aria-pressed={sent === 'allow'}>Allow</button>
        <button type="button" class="kk-button" onclick={() => answer('allow_always')} aria-pressed={sent === 'allow_always'}>Always allow</button>
        <button type="button" class="kk-button danger" onclick={() => answer('deny')} aria-pressed={sent === 'deny'}>Deny</button>
      </div>
    {/if}
  {/if}
</section>

<style>
  .kk-approval {
    padding: 10px 14px;
    border: 1px solid var(--kk-border-subtle, CanvasText);
    border-left: 3px solid var(--kk-border-strong, CanvasText);
    border-radius: var(--kk-radius-medium, 0);
    background: var(--kk-surface-card, Canvas);
    font-size: var(--kk-font-size-small, small);
  }
  .open {
    border-left-color: var(--kk-state-warning, Highlight);
    background: var(--kk-state-warning-tint, Canvas);
  }
  .summary {
    margin: 0;
  }
  pre {
    overflow: auto;
    max-height: 240px;
    margin: 8px 0 0;
    padding: 8px 10px;
    border-radius: var(--kk-radius-small, 0);
    background: var(--kk-code-background, Canvas);
    white-space: pre-wrap;
  }
  .q-answers {
    margin: 8px 0 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .q-answer-row {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .q-answer-row dt {
    color: var(--kk-text-secondary, GrayText);
  }
  .q-answer-row dt::after {
    content: ':';
  }
  .q-answer-row dd {
    margin: 0;
    color: var(--kk-text-primary, CanvasText);
    font-weight: var(--kk-font-weight-strong, 500);
  }
  .actions {
    display: flex;
    gap: 6px;
    margin-top: 10px;
  }
</style>

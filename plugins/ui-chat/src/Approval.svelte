<!-- An approval: the agent waits until it is answered here or on another client. -->
<script lang="ts">
  import { isComposing, type Question, type QuestionAnswer, type RendererProps, type TranscriptItem } from '@kumikit/ui-sdk';

  let { item, run }: { item: Extract<TranscriptItem, { kind: 'approval' }>; run: RendererProps['run'] } = $props();

  let sent = $state<string | undefined>();
  let singleChoice = $state<Record<string, string>>({});
  let singleOther = $state<Record<string, boolean>>({});
  let multiChoices = $state<Record<string, string[]>>({});
  let otherText = $state<Record<string, string>>({});

  const resolved = $derived(item.resolution);
  const questions = $derived(item.approval.questions ?? []);
  const hasQuestions = $derived(questions.length > 0);
  const showSummary = $derived(
    !hasQuestions ||
      (item.approval.summary.trim() !== '' &&
        !(questions.length === 1 && questions[0]!.question.trim() === item.approval.summary.trim())),
  );
  const detailText = $derived.by(() => {
    if (hasQuestions) return undefined;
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

  function valuesFor(q: Question): string[] {
    if (!q.multiSelect) {
      if (q.options.length === 0 || singleOther[q.id]) {
        const text = (otherText[q.id] ?? '').trim();
        return text ? [text] : [];
      }
      const picked = singleChoice[q.id];
      return picked ? [picked] : [];
    }
    const chosen = multiChoices[q.id] ?? [];
    const ordered = q.options.map((o) => o.label).filter((l) => chosen.includes(l));
    if (q.allowOther) {
      const text = (otherText[q.id] ?? '').trim();
      if (text && !ordered.includes(text)) ordered.push(text);
    }
    return ordered;
  }

  const canSubmit = $derived(hasQuestions && questions.every((q) => valuesFor(q).length > 0));

  function chooseSingle(qId: string, label: string) {
    singleOther = { ...singleOther, [qId]: false };
    singleChoice = { ...singleChoice, [qId]: label };
  }

  function chooseSingleOther(qId: string) {
    singleOther = { ...singleOther, [qId]: true };
  }

  function toggleMulti(qId: string, label: string, checked: boolean) {
    const current = multiChoices[qId] ?? [];
    const next = checked ? (current.includes(label) ? current : [...current, label]) : current.filter((x) => x !== label);
    multiChoices = { ...multiChoices, [qId]: next };
  }

  function setOther(q: Question, value: string) {
    otherText = { ...otherText, [q.id]: value };
    if (!q.multiSelect && q.options.length > 0) {
      singleOther = { ...singleOther, [q.id]: true };
    }
  }

  function onInputKeydown(e: KeyboardEvent) {
    if (e.key === 'Enter' && isComposing(e)) {
      e.preventDefault();
    }
  }

  function answer(decision: 'allow' | 'allow_always' | 'deny') {
    sent = decision;
    void run('approval.respond', { approval: item.approval.id, decision });
  }

  function submitQuestions(e: SubmitEvent) {
    e.preventDefault();
    if (!canSubmit || resolved) return;
    sent = 'allow';
    const answers: QuestionAnswer[] = questions.map((q) => ({ question: q.id, values: valuesFor(q) }));
    void run('approval.respond', { approval: item.approval.id, decision: 'allow', answers });
  }

  function answerFor(qId: string): string {
    const found = item.answers?.find((a) => a.question === qId);
    return found ? found.values.join(', ') : '';
  }
</script>

<section
  class="kk-approval"
  class:open={!resolved}
  data-approval-id={item.approval.id}
  aria-label={hasQuestions ? 'Questions' : 'Approval'}
>
  {#if hasQuestions}
    <p class="summary">
      <strong>{resolved ? questionWords[resolved] ?? resolved : 'Needs your answer'}{#if showSummary}:{/if}</strong>
      {#if showSummary} {item.approval.summary}{/if}
    </p>

    {#if !resolved}
      <form class="q-form" onsubmit={submitQuestions}>
        {#each questions as q (q.id)}
          <fieldset class="q-group">
            <legend class="q-legend">
              {#if q.header}<span class="q-header">{q.header}</span>{/if}
              <span class="q-text">{q.question}</span>
            </legend>

            {#if q.options.length > 0}
              <div class="q-options">
                {#each q.options as opt (opt.label)}
                  {@const checked = q.multiSelect
                    ? (multiChoices[q.id] ?? []).includes(opt.label)
                    : !singleOther[q.id] && singleChoice[q.id] === opt.label}
                  <label class="q-option" class:selected={checked}>
                    {#if q.multiSelect}
                      <input
                        type="checkbox"
                        checked={checked}
                        onchange={(e) => toggleMulti(q.id, opt.label, e.currentTarget.checked)}
                      />
                    {:else}
                      <input
                        type="radio"
                        name={`kk-q-${item.approval.id}-${q.id}`}
                        checked={checked}
                        onchange={() => chooseSingle(q.id, opt.label)}
                      />
                    {/if}
                    <span class="q-option-body">
                      <span class="q-label">{opt.label}</span>
                      {#if opt.description}<span class="q-desc">{opt.description}</span>{/if}
                    </span>
                  </label>
                {/each}
              </div>
            {/if}

            {#if q.allowOther}
              {#if !q.multiSelect && q.options.length > 0}
                {@const isOther = Boolean(singleOther[q.id])}
                <div class="q-option q-other" class:selected={isOther}>
                  <label class="q-other-radio">
                    <input
                      type="radio"
                      name={`kk-q-${item.approval.id}-${q.id}`}
                      checked={isOther}
                      onchange={() => chooseSingleOther(q.id)}
                    />
                    <span class="q-label">Other</span>
                  </label>
                  <input
                    type="text"
                    class="q-input"
                    aria-label={`Other answer for ${q.header ?? q.question}`}
                    placeholder="Write your own answer…"
                    value={otherText[q.id] ?? ''}
                    onfocus={() => chooseSingleOther(q.id)}
                    oninput={(e) => setOther(q, e.currentTarget.value)}
                    onkeydown={onInputKeydown}
                  />
                </div>
              {:else}
                <div class="q-free">
                  <input
                    type="text"
                    class="q-input"
                    aria-label={q.options.length > 0 ? `Other answer for ${q.header ?? q.question}` : q.question}
                    placeholder={q.options.length > 0 ? 'Other (optional)…' : 'Write your answer…'}
                    value={otherText[q.id] ?? ''}
                    oninput={(e) => setOther(q, e.currentTarget.value)}
                    onkeydown={onInputKeydown}
                  />
                </div>
              {/if}
            {/if}
          </fieldset>
        {/each}

        <div class="actions" role="group" aria-label="Answer">
          <button type="submit" class="kk-button primary" disabled={!canSubmit} aria-pressed={sent === 'allow'}>
            Submit
          </button>
          <button type="button" class="kk-button danger" onclick={() => answer('deny')} aria-pressed={sent === 'deny'}>
            Decline
          </button>
        </div>
      </form>
    {:else if resolved === 'allow' && item.answers && item.answers.length > 0}
      <dl class="q-answers">
        {#each questions as q (q.id)}
          <div class="q-answer-row">
            <dt>{q.header ?? q.question}</dt>
            <dd>{answerFor(q.id)}</dd>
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
  .q-form {
    display: flex;
    flex-direction: column;
    gap: 12px;
    margin-top: 10px;
  }
  .q-group {
    margin: 0;
    padding: 0;
    border: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .q-legend {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 6px;
    padding: 0;
    margin-bottom: 4px;
    font-weight: var(--kk-font-weight-strong, 600);
    color: var(--kk-text-primary, CanvasText);
  }
  .q-header {
    padding: 1px 6px;
    border-radius: var(--kk-radius-small, 0);
    background: var(--kk-accent-tint, Highlight);
    color: var(--kk-accent, HighlightText);
    font-size: var(--kk-font-size-small, small);
  }
  .q-options {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .q-option {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    padding: 6px 8px;
    border: 1px solid var(--kk-border-subtle, CanvasText);
    border-radius: var(--kk-radius-small, 0);
    background: var(--kk-surface-card, Canvas);
    cursor: pointer;
  }
  .q-option:hover {
    background: var(--kk-surface-hover, Canvas);
  }
  .q-option.selected {
    border-color: var(--kk-accent, Highlight);
    background: var(--kk-surface-selected, Canvas);
  }
  .q-option input[type='radio'],
  .q-option input[type='checkbox'] {
    margin: 2px 0 0;
    flex-shrink: 0;
  }
  .q-option-body {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .q-label {
    color: var(--kk-text-primary, CanvasText);
    font-weight: var(--kk-font-weight-strong, 500);
  }
  .q-desc {
    color: var(--kk-text-secondary, GrayText);
  }
  .q-other {
    flex-direction: column;
    align-items: stretch;
    gap: 6px;
    cursor: default;
  }
  .q-other-radio {
    display: flex;
    align-items: center;
    gap: 8px;
    cursor: pointer;
  }
  .q-free {
    display: flex;
  }
  .q-input {
    width: 100%;
    box-sizing: border-box;
    padding: 6px 8px;
    border: 1px solid var(--kk-border-subtle, CanvasText);
    border-radius: var(--kk-radius-small, 0);
    background: var(--kk-surface-input, Field);
    color: var(--kk-text-primary, FieldText);
    font: inherit;
  }
  .q-input:focus {
    outline: 2px solid var(--kk-focus, Highlight);
    outline-offset: -1px;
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

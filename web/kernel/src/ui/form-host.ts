/** Mounts the UI kernel's shared form renderer (`Form.svelte`) behind the framework-free
 * `@kumikit/ui-sdk` `FormHandle` contract (ADR 0052 §7). */
import type { FormHandle, FormMountOptions, FormValues } from '@kumikit/ui-sdk';
import { mount, unmount } from 'svelte';

import Form from './Form.svelte';

export function mountForm(el: HTMLElement, options: FormMountOptions): FormHandle {
  let latestValues: FormValues = {};
  let latestValid = false;

  const instance = mount(Form, {
    target: el,
    props: {
      schema: options.schema,
      ...(options.idPrefix !== undefined ? { idPrefix: options.idPrefix } : {}),
      ...(options.submitLabel !== undefined ? { submitLabel: options.submitLabel } : {}),
      ...(options.cancelLabel !== undefined ? { cancelLabel: options.cancelLabel } : {}),
      ...(options.cancelTone !== undefined ? { cancelTone: options.cancelTone } : {}),
      ...(options.hideActions !== undefined ? { hideActions: options.hideActions } : {}),
      onChange: (values: FormValues, valid: boolean) => {
        latestValues = values;
        latestValid = valid;
        options.onChange?.(values, valid);
      },
      ...(options.onSubmit !== undefined ? { onSubmit: options.onSubmit } : {}),
      ...(options.onCancel !== undefined ? { onCancel: options.onCancel } : {}),
    },
  });

  return {
    getValues: () => latestValues,
    isValid: () => latestValid,
    unmount: () => {
      void unmount(instance);
    },
  };
}

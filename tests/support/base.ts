import { test } from 'vitest';

export const base = test.extend('resources', ({}, { onCleanup }) => {
  const resources = new DisposableStack();
  onCleanup(() => resources.dispose());
  return resources;
});

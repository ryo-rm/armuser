// A host table alone cannot distinguish default streams from explicit choices.
// Carry the names through object spreads and device overlays.
const choices = Symbol('stdio');

export function streamChoices(options: { stdin?: unknown; stdout?: unknown; stderr?: unknown }): object {
  return { [choices]: (['stdin', 'stdout', 'stderr'] as const).filter((key) => options[key] !== undefined) };
}

export function deviceChoices(host: object, devices: { streams?: unknown; '/dev/tty'?: unknown }): object {
  const names = [...configured(host)];
  if (devices.streams !== undefined) names.push('withDevices streams');
  if (devices['/dev/tty'] !== undefined) names.push('withDevices /dev/tty');
  return { [choices]: names };
}

export function configured(host: object): string[] {
  return (host as { [choices]?: string[] })[choices] ?? [];
}

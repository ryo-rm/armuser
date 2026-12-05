// The examples are for copying: their dependency on @armuser/linux is a range of the version of this repository, which `npm install` in a copy takes from
// the registry, and the workspace links the local package for it.
import { describe, expect, test } from 'vitest';
import linux from '../../../packages/linux/package.json';
import nodeApi from '../../../packages/node-api/package.json';
import addon from '../../worker-addon/package.json';
import command from '../../worker-command/package.json';
import server from '../package.json';

describe('@armuser/linux in the dependencies of an example', () => {
  test.each([['worker-server', server], ['worker-command', command]])('of %s is a range of the repository version', (_, example) => {
    expect(example.dependencies['@armuser/linux']).toBe(`^${linux.version}`);
  });

  test('@armuser/node-api of worker-addon is a range of the repository version', () => {
    expect(addon.dependencies['@armuser/node-api']).toBe(`^${nodeApi.version}`);
  });
});

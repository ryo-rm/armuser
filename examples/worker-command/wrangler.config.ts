// cf builds this project with Wrangler, which reads its build settings from here.
import { defineWranglerConfig } from 'wrangler/experimental-config';

export default defineWranglerConfig({
  assetsDirectory: './assets',
});

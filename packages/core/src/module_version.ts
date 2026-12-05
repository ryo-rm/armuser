/**
 * Why a loader of version `loader` cannot use a module whose armu_version is `module` (cpu.h: major << 16 | minor << 8 | patch): the module is of another
 * major version, or older than the loader. null when it can. The version of a loader is that of its package (PACKAGE_VERSION of its version.js, which
 * the build writes from package.json).
 */
export function moduleRefusal(module: number, loader: number): string | null {
  if (module >>> 16 === loader >>> 16 && module >= loader) return null;
  return `the module is version ${module >>> 16}.${(module >>> 8) & 255}.${module & 255}, which this loader cannot use`;
}

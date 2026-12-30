// What Arm's feature description (Features.json of AARCHMRS, a pinned download) makes mandatory at each level of the architecture: the expectation of levels.test.ts.
// The rule read from the file: a constraint "L ==> F" where L is a version (vNApM) alone or with FEAT_FP or FEAT_AdvSIMD (the base of every engine) makes F
// mandatory at that version, as does each feature of the right side of a constraint of that form with a conjunction on the right (v9.0 and FEAT_FHM).
// A version implies the versions its own constraints name ("v9Ap1 ==> (v9Ap0 && v8Ap6)"). A constraint with another feature on the left (FEAT_FHM with
// FEAT_FP16 from v8.4) makes nothing mandatory: the core has no such feature in a set of a level.
export type Node = { _type: string; value?: string; op?: string; left?: Node; right?: Node; expr?: Node };

const id = (n: Node): string | null => (n._type === 'AST.Identifier' ? n.value! : null);
const conjuncts = (n: Node): Node[] => (n._type === 'AST.BinaryOp' && n.op === '&&' ? [...conjuncts(n.left!), ...conjuncts(n.right!)] : [n]);
const isVersion = (s: string | null | undefined): boolean => /^v[89]Ap\d+$/.test(s ?? '');
export const implications = (parameters: { constraints: Node[] }[]): Node[] => parameters.flatMap((p) => p.constraints).filter((c) => c._type === 'AST.BinaryOp' && c.op === '==>');

export const BASE = ['FEAT_FP', 'FEAT_AdvSIMD'];

export interface Mandatory {
  /** Whether a constraint of the file makes the feature mandatory at some version. */
  ever(feature: string): boolean;
  /** Whether the feature is mandatory at the level, named as the core names it ("v8.3"). */
  at(feature: string, level: string): boolean;
}

/** The mandatory features of the constraints: the implications of the file. */
export function mandatory(constraints: Node[]): Mandatory {
  // version -> the versions it implies (itself included)
  const implied = (version: string): Set<string> => {
    const out = new Set([version]);
    for (let again = true; again;) {
      again = false;
      for (const c of constraints) {
        const left = id(c.left!);
        if (!left || !out.has(left) || !isVersion(left)) continue;
        for (const r of conjuncts(c.right!)) {
          const right = id(r);
          if (right && isVersion(right) && !out.has(right)) { out.add(right); again = true; }
        }
      }
    }
    return out;
  };
  // feature -> the versions where it becomes mandatory
  const since = new Map<string, string[]>();
  for (const c of constraints) {
    const left = conjuncts(c.left!).map(id);
    const versions = left.filter((x): x is string => isVersion(x));
    if (versions.length !== 1 || !left.every((x) => x && (isVersion(x) || BASE.includes(x)))) continue;
    for (const r of conjuncts(c.right!)) {
      const feature = id(r);
      if (feature?.startsWith('FEAT_')) since.set(feature, [...(since.get(feature) ?? []), versions[0]]);
    }
  }
  return {
    ever: (feature) => since.has(feature),
    at: (feature, level) => {
      const have = implied(level.replace(/^v(\d)\.(\d)$/, 'v$1Ap$2'));
      return (since.get(feature) ?? []).some((v) => have.has(v));
    },
  };
}

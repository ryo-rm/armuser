// features_ast.ts : the constraints of Arm's Features.json (the AARCHMRS file of tests/e2e/inputs.cmake) as a syntax tree, and the small queries on it that coverage.ts and packages/core/test/mandatory.ts share.
export type Node = { _type: string; value?: string; op?: string; left?: Node; right?: Node; expr?: Node };

export const id = (n: Node): string | null => (n._type === 'AST.Identifier' ? n.value! : null);
export const conjuncts = (n: Node): Node[] => (n._type === 'AST.BinaryOp' && n.op === '&&' ? [...conjuncts(n.left!), ...conjuncts(n.right!)] : [n]);
export const isVersion = (s: string | null | undefined): boolean => /^v[89]Ap\d+$/.test(s ?? '');
export const implications = (parameters: { constraints: Node[] }[]): Node[] => parameters.flatMap((p) => p.constraints).filter((c) => c._type === 'AST.BinaryOp' && c.op === '==>');

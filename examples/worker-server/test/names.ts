// Names that an upload refuses as they are, with the contents the guest must read from them.
export const UNUSUAL_NAMES: Record<string, string> = { '%name%.txt': 'percent\n', 'a b.txt': 'space\n', 'é.txt': 'accent\n', 'q?x#y': 'query\n' };

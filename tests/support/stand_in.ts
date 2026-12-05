// The SHA-256 of the stand-in program of @armuser/linux/ffi as the pinned compiler builds it from packages/linux/src/ffi/stand_in.c: the package ships these bytes,
// so a change of the source or of the compiler shows here and is a change of this line.
export const STAND_IN_SHA256 = '3fe55dd6bed3b7bdba09ed9fe20eb718f9fb727253f26d79fc68a9a840a97fbc';
// The SHA-256 of libnode_api.so: packages/node-api/src/node-api/node_api.S (tools/gen_node_api.ts made it from the pinned headers) and the compiler alone decide its bytes.
export const LIBRARY_SHA256 = 'dedbd858ce6c70a0292fe992df5d86b34c430ee130ece9f8daa451f69d392914';

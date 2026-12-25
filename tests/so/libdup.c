int dup_value = DUP_ID;
int *dup_pointer = &dup_value;
int dup_get(void) { return dup_value; }
int dup_call(void) { return dup_get(); }
int dup_weak(void) { return DUP_ID; }

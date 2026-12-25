extern int dup_value;
int dup_get(void);
int dup_weak(void) __attribute__((weak));
int *use_pointer = &dup_value;
int use_get(void) { return dup_get(); }
int use_has_weak(void) { return dup_weak != 0; }

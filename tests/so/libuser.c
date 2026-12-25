int rt_which(void);
int *rt_state(void);
int *rt_shared_state(void) __attribute__((weak));
int user_which(void) { return rt_which(); }
int *user_state(void) { return rt_state(); }
int *user_shared_state(void) { return rt_shared_state ? rt_shared_state() : 0; }

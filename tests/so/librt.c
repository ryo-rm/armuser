static int rt_state_word;
int rt_which(void) { return RT_ID; }
int *rt_state(void) { return &rt_state_word; }
#if RT_ID == 2
int *rt_shared_state(void) { return &rt_state_word; }
#endif

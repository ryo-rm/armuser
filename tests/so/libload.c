/* No C library: a function that has the embedder load a library while the calling thread is in it. */
int so_host_load(void);
int load_then_add(int x) { return so_host_load() + x; }

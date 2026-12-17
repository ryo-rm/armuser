void rotate(const float *restrict p, float *restrict out, long n) {
    do {
        for (int i = 0; i < 64; i++) {
            float x = p[i], y = p[i + 64], z = p[i + 128], w = p[i + 192];
            float a = p[i + 256], b = p[i + 320], c = p[i + 384];
            float u = 2 * (y * c - z * b), v = 2 * (z * a - x * c), t = 2 * (x * b - y * a);
            out[i] = a + w * u + y * t - z * v;
            out[i + 64] = b + w * v + z * u - x * t;
            out[i + 128] = c + w * t + x * v - y * u;
        }
        __asm__ volatile("" ::: "memory");
    } while (--n);
    __asm__ volatile("brk #0");
}

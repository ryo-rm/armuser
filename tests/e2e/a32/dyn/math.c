#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

static int compare(const void *a, const void *b) {
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}

int main(void) {
    double a[] = {sqrt(81), cos(0), exp2(2)};
    qsort(a, 3, sizeof(*a), compare);
    struct timespec t;
    if (time(NULL) == (time_t)-1 || clock_gettime(CLOCK_MONOTONIC, &t) || t.tv_nsec < 0 || t.tv_nsec >= 1000000000)
        return 1;
    printf("sorted %.1f %.1f %.1f, clock ok\n", a[0], a[1], a[2]);
    return 0;
}

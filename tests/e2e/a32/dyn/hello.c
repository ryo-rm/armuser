#include <stdio.h>

int main(void) {
    printf("hello from armhf, %d bits\n", (int)(8 * sizeof(void *)));
    return 0;
}

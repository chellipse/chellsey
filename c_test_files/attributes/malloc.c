#include <stdlib.h>

static void release(void *pointer) {
    free(pointer);
}

static int *allocate(void) __attribute__((malloc, malloc(release, 1)));
static int *allocate(void) {
    return malloc(sizeof(int));
}

int main(void) {
    int *number = allocate();
    if (number == (void *)0)
        return 0;
    *number = 3;
    int result = *number - 3;
    release(number);
    return result;
}

// std: gnu17
// GNU static compound literals before C23: `(static T){...}` has static
// storage duration in GNU modes, including `_Thread_local` forms.

static int *sp = &(static int){7};

int main(void) {
    if (*sp != 7) return 1;
    *sp = 8;
    if (*(static int[]){8} != 8) return 2;
    static _Thread_local int tv = (static _Thread_local int){3};
    if (tv != 3) return 3;
    if ((static int){3} != 3) return 4;
    return 0;
}

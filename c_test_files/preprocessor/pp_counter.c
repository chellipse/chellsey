/* GNU `__COUNTER__`: expands to 0, 1, 2, ... per translation unit. A macro
   argument mentioning it is prescanned once, so repeating the parameter
   reuses the value; unused, stringized, and pasted arguments never expand
   it. */

#define TWICE(x) ((x) + (x))
#define DROP(x) 42
#define STR(x) #x
#define CAT(a, b) a##b

int vals[] = {
    __COUNTER__,          /* 0 */
    __COUNTER__,          /* 1 */
    TWICE(__COUNTER__),   /* 2, twice */
    DROP(__COUNTER__),    /* unused argument */
    __COUNTER__,          /* 3 */
};

int main(void) {
    int ok = 0;
    if (vals[0] == 0) ok += 1;
    if (vals[1] == 1) ok += 2;
    if (vals[2] == 4) ok += 4;
    if (vals[3] == 42) ok += 8;
    if (vals[4] == 3) ok += 16;
    const char *s __attribute__((unused)) = STR(__COUNTER__);
    if (CAT(__COUNTE, R__) == 4) ok += 32;
    if (__COUNTER__ == 5) ok += 64;
    return ok == 127 ? 0 : 1;
}

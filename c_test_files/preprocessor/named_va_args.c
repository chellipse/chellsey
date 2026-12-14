/* GNU named variadic macros (`args...`), accepted in every mode, and the
   `, ## args` / `, ##__VA_ARGS__` comma-swallowing extension: an empty
   variadic argument deletes the preceding comma, a non-empty one keeps
   it. Omitting the variadic argument altogether makes it empty. */
#define FIRST(a, args...) (a)
#define ADD(a, args...) two(a, args)
#define DROP_COMMA(a, args...) one(a, ##args)
#define DROP_COMMA_STD(a, ...) one(a, ##__VA_ARGS__)
#define STR(args...) #args
#define GROUP(TAG, NAME, MEMBERS...) struct TAG { MEMBERS } NAME;

GROUP(S, s, int x; int y;)

static int one(int a) { return a; }
static int two(int a, int b) { return a + b; }

int main(void)
{
    int fails = 0;

    /* The named tail collects the remaining arguments, commas included. */
    if (FIRST(1) != 1) fails += 1;
    if (FIRST(1, 2, 3) != 1) fails += 1;
    if (ADD(1, 2) != 3) fails += 1;

    /* `, ##args`: empty tail drops the comma, so the one-argument call
       and the group macro (linux/stddef.h's shape) both work. */
    if (DROP_COMMA(3) != 3) fails += 1;
    if (DROP_COMMA_STD(4) != 4) fails += 1;
    s.x = 4;
    s.y = 5;
    if (s.x + s.y != 9) fails += 1;

    /* Stringizing the named parameter. */
    char *text = STR(1, 2);
    if (text[0] != '1' || text[1] != ',' || text[2] != ' ' || text[3] != '2') fails += 1;

    return fails;
}

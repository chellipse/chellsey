/* A header name follows the `%:` digraph just as it follows `#` (N3220 6.4.6p3,
   6.4.7p1), so `dev` inside `</dev/null>` is not a macro use. */
#define dev wrong
int main(void) {
    int x =
%:embed </dev/null> if_empty(42)
    ;
    return x;
}

/* GNU extension (directives.c case 58): a directive inside a `_Pragma`
   operand is executed and the operand continues after it, as in gcc. */

_Pragma("chellsey_unknown"
#define Y 3
)

int main(void) {
    return Y == 3 ? 0 : 1;
}

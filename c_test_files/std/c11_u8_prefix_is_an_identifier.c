// std: c11
// Before C23 there are no `u8` character constants: `u8'a'` is the
// identifier `u8` followed by the character constant `'a'`.
#define u8
int main(void) { return u8'a' - 90; }

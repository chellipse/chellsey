/* ISO C digraph `%:` must act as `#` for preprocessing directives. */
%:define X 42
int main(void) { return X; }

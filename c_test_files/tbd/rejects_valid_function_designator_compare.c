/* Valid C23: function designator compared with itself (decays to a
   function pointer). gcc -std=c23 -pedantic-errors accepts. chellsey
   rejects with "function designators are not yet supported (TBD)":
   a function name used as a value (anything but a direct call) is TBD. */
int f(void) { return 1; }
int main(void) { return f == f; }

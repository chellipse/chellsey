// error: invalid type specifier combination
// std: c17
__signed__ float value;
// ---
// error: both `signed` and `unsigned` in one specifier run
// std: c17
__signed unsigned int value;

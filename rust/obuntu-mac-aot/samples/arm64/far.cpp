// The library half of throw.cpp: throws to whoever called.
extern "C" __attribute__((noinline)) void thrower(int n) {
  if (n == 0) throw 42;
  thrower(n - 1);
  __asm__ volatile("");
}
extern "C" void call_back(void (*f)(int), int n) { f(n); __asm__ volatile(""); }

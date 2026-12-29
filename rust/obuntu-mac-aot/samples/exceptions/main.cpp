// C++ exceptions through many frames, large ones, nested ones and on many threads at once.
// Prints "exceptions: 0 wrong". Built by build.sh for both kinds of Mac.
extern "C" { int printf(const char*,...); void exit(int); typedef void* pthread_t; int pthread_create(pthread_t*,const void*,void*(*)(void*),void*); int pthread_join(pthread_t,void**); void* malloc(unsigned long); }
struct Err { int v; Err(int v):v(v){} Err(const Err&o):v(o.v){} virtual ~Err(){} };
struct Sub : Err { Sub(int v):Err(v){} };
static __thread int gone; struct Drop { ~Drop(){ gone++; } };
__attribute__((noinline)) int deep(int n,int v){ Drop d; volatile char big[64]; big[n%64]=n; if(n==0){ if(v&1) throw Sub(v); if(v&2) throw v; throw "text"; } return deep(n-1,v)+big[n%64]; }
__attribute__((noinline)) int big_frame(int v){ volatile char room[200000]; room[v]=1; return deep(3,v)+room[v]; }
__attribute__((noinline)) int nested(int v){ try { return big_frame(v); } catch(int i){ try { throw Sub(i*10); } catch(Err&e){ return e.v; } } }
static int one(int v){ gone=0; try { return nested(v); } catch(const Err&e){ return 1000+e.v+gone; } catch(const char*s){ return 2000+s[0]+gone; } }
__attribute__((noinline)) static int again(){ try { try { deep(2,1); } catch(...) { throw; } } catch(Sub&s){ return s.v; } return -1; }
static void* many(void*p){ long bad=0; for(int i=0;i<3000;i++){ if(one(1)!=1005) bad++; if(one(2)!=20) bad++; if(one(4)!=2000+'t'+4) bad++; } return (void*)bad; }
int main(){ int bad=0; if(one(1)!=1005||one(2)!=20||one(4)!=2000+'t'+4||again()!=1) { bad++; printf("wrong: %d %d %d %d\n",one(1),one(2),one(4),again()); }
 pthread_t t[8]; for(int i=0;i<8;i++) pthread_create(&t[i],0,many,0); for(int i=0;i<8;i++){ void*r; pthread_join(t[i],&r); bad+=(long)r; } printf("exceptions: %d wrong\n",bad); return bad!=0; }

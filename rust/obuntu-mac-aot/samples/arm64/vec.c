#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
static uint32_t s=99; static uint32_t rnd(void){s^=s<<13;s^=s>>17;s^=s<<5;return s;}
static uint64_t H=14695981039346656037ull; static void h(const void*p,size_t n){const uint8_t*b=p;for(size_t i=0;i<n;i++){H^=b[i];H*=1099511628211ull;}}
static void show(const char*n){printf("%-26s %016llx\n",n,(unsigned long long)H);H=14695981039346656037ull;}
static uint8_t A[4][16] __attribute__((aligned(16)));
static void fill(void){for(int i=0;i<4;i++)for(int j=0;j<16;j+=4){uint32_t r=rnd();if((rnd()&3)==0){static const uint32_t e[]={0,~0u,0x80000000u,0x7fffffff,0x80808080,0x7f7f7f7f,0x80008000,0x7fff7fff};r=e[rnd()&7];}if((rnd()&3)==0&&i)memcpy(&r,A[i-1]+j,4);memcpy(A[i]+j,&r,4);}}
#define NI __attribute__((noinline))
#define R(T,x) ({T _t;memcpy(&_t,x,sizeof _t);_t;})
typedef int8_t v_int8_8 __attribute__((vector_size(8)));
NI static v_int8_8 v_int8_8_add(v_int8_8 a,v_int8_8 b,v_int8_8 c){return a+b;}
NI static v_int8_8 v_int8_8_sub(v_int8_8 a,v_int8_8 b,v_int8_8 c){return a-b;}
NI static v_int8_8 v_int8_8_mul(v_int8_8 a,v_int8_8 b,v_int8_8 c){return a*b;}
NI static v_int8_8 v_int8_8_and(v_int8_8 a,v_int8_8 b,v_int8_8 c){return a&b;}
NI static v_int8_8 v_int8_8_bic(v_int8_8 a,v_int8_8 b,v_int8_8 c){return a&~b;}
NI static v_int8_8 v_int8_8_orn(v_int8_8 a,v_int8_8 b,v_int8_8 c){return a|~b;}
NI static v_int8_8 v_int8_8_eor(v_int8_8 a,v_int8_8 b,v_int8_8 c){return a^b;}
NI static v_int8_8 v_int8_8_bsl(v_int8_8 a,v_int8_8 b,v_int8_8 c){return (a&b)|(~a&c);}
NI static v_int8_8 v_int8_8_bit(v_int8_8 a,v_int8_8 b,v_int8_8 c){return (a&~c)|(b&c);}
NI static v_int8_8 v_int8_8_mla(v_int8_8 a,v_int8_8 b,v_int8_8 c){return a+b*c;}
NI static v_int8_8 v_int8_8_mls(v_int8_8 a,v_int8_8 b,v_int8_8 c){return a-b*c;}
NI static v_int8_8 v_int8_8_neg(v_int8_8 a,v_int8_8 b,v_int8_8 c){return -a;}
NI static v_int8_8 v_int8_8_not(v_int8_8 a,v_int8_8 b,v_int8_8 c){return ~a;}
NI static v_int8_8 v_int8_8_eq(v_int8_8 a,v_int8_8 b,v_int8_8 c){return (v_int8_8)(a==b);}
NI static v_int8_8 v_int8_8_gt(v_int8_8 a,v_int8_8 b,v_int8_8 c){return (v_int8_8)(a>b);}
NI static v_int8_8 v_int8_8_ge(v_int8_8 a,v_int8_8 b,v_int8_8 c){return (v_int8_8)(a>=b);}
NI static v_int8_8 v_int8_8_eq0(v_int8_8 a,v_int8_8 b,v_int8_8 c){return (v_int8_8)(a==0);}
NI static v_int8_8 v_int8_8_lt0(v_int8_8 a,v_int8_8 b,v_int8_8 c){return (v_int8_8)(a<0);}
NI static v_int8_8 v_int8_8_le0(v_int8_8 a,v_int8_8 b,v_int8_8 c){return (v_int8_8)(a<=0);}
NI static v_int8_8 v_int8_8_gt0(v_int8_8 a,v_int8_8 b,v_int8_8 c){return (v_int8_8)(a>0);}
NI static v_int8_8 v_int8_8_tst(v_int8_8 a,v_int8_8 b,v_int8_8 c){return (v_int8_8)((a&b)!=0);}
NI static v_int8_8 v_int8_8_max(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_elementwise_max(a,b);}
NI static v_int8_8 v_int8_8_min(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_elementwise_min(a,b);}
NI static v_int8_8 v_int8_8_adds(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_elementwise_add_sat(a,b);}
NI static v_int8_8 v_int8_8_subs(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_elementwise_sub_sat(a,b);}
NI static v_int8_8 v_int8_8_rbit(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_elementwise_bitreverse(a);}
NI static v_int8_8 v_int8_8_shl3(v_int8_8 a,v_int8_8 b,v_int8_8 c){return a<<3;}
NI static v_int8_8 v_int8_8_shr3(v_int8_8 a,v_int8_8 b,v_int8_8 c){return a>>3;}
NI static v_int8_8 v_int8_8_ssra(v_int8_8 a,v_int8_8 b,v_int8_8 c){return a+(b>>5);}
NI static v_int8_8 v_int8_8_sli(v_int8_8 a,v_int8_8 b,v_int8_8 c){return (a&((int8_t)7))|(b<<3);}
NI static v_int8_8 v_int8_8_shlv(v_int8_8 a,v_int8_8 b,v_int8_8 c){return a<<(b&7);}
NI static v_int8_8 v_int8_8_shrv(v_int8_8 a,v_int8_8 b,v_int8_8 c){return a>>(b&7);}
NI static v_int8_8 v_int8_8_addp1(v_int8_8 a,v_int8_8 b,v_int8_8 c){return a+((v_int8_8){}+1);}
NI static v_int8_8 v_int8_8_sum(v_int8_8 a,v_int8_8 b,v_int8_8 c){return ((v_int8_8){})+__builtin_reduce_add(a);}
NI static v_int8_8 v_int8_8_rmax(v_int8_8 a,v_int8_8 b,v_int8_8 c){return ((v_int8_8){})+__builtin_reduce_max(a);}
NI static v_int8_8 v_int8_8_rmin(v_int8_8 a,v_int8_8 b,v_int8_8 c){return ((v_int8_8){})+__builtin_reduce_min(a);}
NI static v_int8_8 v_int8_8_dup(v_int8_8 a,v_int8_8 b,v_int8_8 c){return ((v_int8_8){})+a[7];}
NI static v_int8_8 v_int8_8_ins(v_int8_8 a,v_int8_8 b,v_int8_8 c){return ({v_int8_8 r=a;r[4]=b[0];r[0]=c[7];r;});}
NI static v_int8_8 v_int8_8_insg(v_int8_8 a,v_int8_8 b,v_int8_8 c){return ({v_int8_8 r=a;r[7]=((int8_t)(a[0]*3+1));r;});}
NI static v_int8_8 v_int8_8_shr1top(v_int8_8 a,v_int8_8 b,v_int8_8 c){return a>>7;}
NI static v_int8_8 v_int8_8_hadd(v_int8_8 a,v_int8_8 b,v_int8_8 c){return (a>>1)+(b>>1);}
NI static v_int8_8 v_int8_8_abs(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_elementwise_abs(a);}
NI static v_int8_8 v_int8_8_shuf0(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,0,2,4,6,8,10,12,14);}
NI static v_int8_8 v_int8_8_shuf1(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,1,3,5,7,9,11,13,15);}
NI static v_int8_8 v_int8_8_shuf2(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,0,8,1,9,2,10,3,11);}
NI static v_int8_8 v_int8_8_shuf3(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,4,12,5,13,6,14,7,15);}
NI static v_int8_8 v_int8_8_shuf4(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,0,8,2,10,4,12,6,14);}
NI static v_int8_8 v_int8_8_shuf5(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,1,9,3,11,5,13,7,15);}
NI static v_int8_8 v_int8_8_shuf6(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,7,6,5,4,3,2,1,0);}
NI static v_int8_8 v_int8_8_shuf7(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,1,0,3,2,5,4,7,6);}
NI static v_int8_8 v_int8_8_shuf8(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,1,2,3,4,5,6,7,8);}
NI static v_int8_8 v_int8_8_shuf9(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,7,8,9,10,11,12,13,14);}
NI static v_int8_8 v_int8_8_shuf10(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,1,1,1,1,1,1,1,1);}
NI static v_int8_8 v_int8_8_shuf11(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,10,4,12,1,2,3,11,1);}
NI static v_int8_8 v_int8_8_shuf12(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,6,1,2,13,13,2,7,2);}
NI static v_int8_8 v_int8_8_shuf13(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,13,1,3,7,1,12,1,7);}
NI static v_int8_8 v_int8_8_shuf14(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,1,4,9,13,4,3,9,5);}
NI static v_int8_8 v_int8_8_shuf15(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,3,6,11,3,2,1,6,15);}
NI static v_int8_8 v_int8_8_shuf16(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_shufflevector(a,b,13,10,14,14,11,9,7,5);}
typedef int8_t v_int8_16 __attribute__((vector_size(16)));
NI static v_int8_16 v_int8_16_add(v_int8_16 a,v_int8_16 b,v_int8_16 c){return a+b;}
NI static v_int8_16 v_int8_16_sub(v_int8_16 a,v_int8_16 b,v_int8_16 c){return a-b;}
NI static v_int8_16 v_int8_16_mul(v_int8_16 a,v_int8_16 b,v_int8_16 c){return a*b;}
NI static v_int8_16 v_int8_16_and(v_int8_16 a,v_int8_16 b,v_int8_16 c){return a&b;}
NI static v_int8_16 v_int8_16_bic(v_int8_16 a,v_int8_16 b,v_int8_16 c){return a&~b;}
NI static v_int8_16 v_int8_16_orn(v_int8_16 a,v_int8_16 b,v_int8_16 c){return a|~b;}
NI static v_int8_16 v_int8_16_eor(v_int8_16 a,v_int8_16 b,v_int8_16 c){return a^b;}
NI static v_int8_16 v_int8_16_bsl(v_int8_16 a,v_int8_16 b,v_int8_16 c){return (a&b)|(~a&c);}
NI static v_int8_16 v_int8_16_bit(v_int8_16 a,v_int8_16 b,v_int8_16 c){return (a&~c)|(b&c);}
NI static v_int8_16 v_int8_16_mla(v_int8_16 a,v_int8_16 b,v_int8_16 c){return a+b*c;}
NI static v_int8_16 v_int8_16_mls(v_int8_16 a,v_int8_16 b,v_int8_16 c){return a-b*c;}
NI static v_int8_16 v_int8_16_neg(v_int8_16 a,v_int8_16 b,v_int8_16 c){return -a;}
NI static v_int8_16 v_int8_16_not(v_int8_16 a,v_int8_16 b,v_int8_16 c){return ~a;}
NI static v_int8_16 v_int8_16_eq(v_int8_16 a,v_int8_16 b,v_int8_16 c){return (v_int8_16)(a==b);}
NI static v_int8_16 v_int8_16_gt(v_int8_16 a,v_int8_16 b,v_int8_16 c){return (v_int8_16)(a>b);}
NI static v_int8_16 v_int8_16_ge(v_int8_16 a,v_int8_16 b,v_int8_16 c){return (v_int8_16)(a>=b);}
NI static v_int8_16 v_int8_16_eq0(v_int8_16 a,v_int8_16 b,v_int8_16 c){return (v_int8_16)(a==0);}
NI static v_int8_16 v_int8_16_lt0(v_int8_16 a,v_int8_16 b,v_int8_16 c){return (v_int8_16)(a<0);}
NI static v_int8_16 v_int8_16_le0(v_int8_16 a,v_int8_16 b,v_int8_16 c){return (v_int8_16)(a<=0);}
NI static v_int8_16 v_int8_16_gt0(v_int8_16 a,v_int8_16 b,v_int8_16 c){return (v_int8_16)(a>0);}
NI static v_int8_16 v_int8_16_tst(v_int8_16 a,v_int8_16 b,v_int8_16 c){return (v_int8_16)((a&b)!=0);}
NI static v_int8_16 v_int8_16_max(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_elementwise_max(a,b);}
NI static v_int8_16 v_int8_16_min(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_elementwise_min(a,b);}
NI static v_int8_16 v_int8_16_adds(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_elementwise_add_sat(a,b);}
NI static v_int8_16 v_int8_16_subs(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_elementwise_sub_sat(a,b);}
NI static v_int8_16 v_int8_16_rbit(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_elementwise_bitreverse(a);}
NI static v_int8_16 v_int8_16_shl3(v_int8_16 a,v_int8_16 b,v_int8_16 c){return a<<3;}
NI static v_int8_16 v_int8_16_shr3(v_int8_16 a,v_int8_16 b,v_int8_16 c){return a>>3;}
NI static v_int8_16 v_int8_16_ssra(v_int8_16 a,v_int8_16 b,v_int8_16 c){return a+(b>>5);}
NI static v_int8_16 v_int8_16_sli(v_int8_16 a,v_int8_16 b,v_int8_16 c){return (a&((int8_t)7))|(b<<3);}
NI static v_int8_16 v_int8_16_shlv(v_int8_16 a,v_int8_16 b,v_int8_16 c){return a<<(b&7);}
NI static v_int8_16 v_int8_16_shrv(v_int8_16 a,v_int8_16 b,v_int8_16 c){return a>>(b&7);}
NI static v_int8_16 v_int8_16_addp1(v_int8_16 a,v_int8_16 b,v_int8_16 c){return a+((v_int8_16){}+1);}
NI static v_int8_16 v_int8_16_sum(v_int8_16 a,v_int8_16 b,v_int8_16 c){return ((v_int8_16){})+__builtin_reduce_add(a);}
NI static v_int8_16 v_int8_16_rmax(v_int8_16 a,v_int8_16 b,v_int8_16 c){return ((v_int8_16){})+__builtin_reduce_max(a);}
NI static v_int8_16 v_int8_16_rmin(v_int8_16 a,v_int8_16 b,v_int8_16 c){return ((v_int8_16){})+__builtin_reduce_min(a);}
NI static v_int8_16 v_int8_16_dup(v_int8_16 a,v_int8_16 b,v_int8_16 c){return ((v_int8_16){})+a[15];}
NI static v_int8_16 v_int8_16_ins(v_int8_16 a,v_int8_16 b,v_int8_16 c){return ({v_int8_16 r=a;r[8]=b[0];r[0]=c[15];r;});}
NI static v_int8_16 v_int8_16_insg(v_int8_16 a,v_int8_16 b,v_int8_16 c){return ({v_int8_16 r=a;r[15]=((int8_t)(a[0]*3+1));r;});}
NI static v_int8_16 v_int8_16_shr1top(v_int8_16 a,v_int8_16 b,v_int8_16 c){return a>>7;}
NI static v_int8_16 v_int8_16_hadd(v_int8_16 a,v_int8_16 b,v_int8_16 c){return (a>>1)+(b>>1);}
NI static v_int8_16 v_int8_16_abs(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_elementwise_abs(a);}
NI static v_int8_16 v_int8_16_shuf0(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,0,2,4,6,8,10,12,14,16,18,20,22,24,26,28,30);}
NI static v_int8_16 v_int8_16_shuf1(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,1,3,5,7,9,11,13,15,17,19,21,23,25,27,29,31);}
NI static v_int8_16 v_int8_16_shuf2(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,0,16,1,17,2,18,3,19,4,20,5,21,6,22,7,23);}
NI static v_int8_16 v_int8_16_shuf3(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,8,24,9,25,10,26,11,27,12,28,13,29,14,30,15,31);}
NI static v_int8_16 v_int8_16_shuf4(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,0,16,2,18,4,20,6,22,8,24,10,26,12,28,14,30);}
NI static v_int8_16 v_int8_16_shuf5(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,1,17,3,19,5,21,7,23,9,25,11,27,13,29,15,31);}
NI static v_int8_16 v_int8_16_shuf6(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,15,14,13,12,11,10,9,8,7,6,5,4,3,2,1,0);}
NI static v_int8_16 v_int8_16_shuf7(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,1,0,3,2,5,4,7,6,9,8,11,10,13,12,15,14);}
NI static v_int8_16 v_int8_16_shuf8(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16);}
NI static v_int8_16 v_int8_16_shuf9(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30);}
NI static v_int8_16 v_int8_16_shuf10(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1);}
NI static v_int8_16 v_int8_16_shuf11(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,15,5,19,31,21,28,18,4,7,26,10,21,9,31,26,2);}
NI static v_int8_16 v_int8_16_shuf12(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,4,20,21,22,31,29,4,5,17,30,4,3,19,28,18,24);}
NI static v_int8_16 v_int8_16_shuf13(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,22,1,29,22,10,7,31,3,13,18,8,15,25,25,31,5);}
NI static v_int8_16 v_int8_16_shuf14(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,10,28,25,17,8,27,17,26,22,24,14,9,5,11,9,14);}
NI static v_int8_16 v_int8_16_shuf15(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,14,0,31,11,16,18,0,9,26,23,20,8,3,29,25,25);}
NI static v_int8_16 v_int8_16_shuf16(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_shufflevector(a,b,25,25,6,30,25,3,12,4,13,28,10,7,21,3,6,0);}
typedef uint8_t v_uint8_8 __attribute__((vector_size(8)));
NI static v_uint8_8 v_uint8_8_add(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return a+b;}
NI static v_uint8_8 v_uint8_8_sub(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return a-b;}
NI static v_uint8_8 v_uint8_8_mul(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return a*b;}
NI static v_uint8_8 v_uint8_8_and(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return a&b;}
NI static v_uint8_8 v_uint8_8_bic(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return a&~b;}
NI static v_uint8_8 v_uint8_8_orn(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return a|~b;}
NI static v_uint8_8 v_uint8_8_eor(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return a^b;}
NI static v_uint8_8 v_uint8_8_bsl(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return (a&b)|(~a&c);}
NI static v_uint8_8 v_uint8_8_bit(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return (a&~c)|(b&c);}
NI static v_uint8_8 v_uint8_8_mla(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return a+b*c;}
NI static v_uint8_8 v_uint8_8_mls(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return a-b*c;}
NI static v_uint8_8 v_uint8_8_neg(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return -a;}
NI static v_uint8_8 v_uint8_8_not(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return ~a;}
NI static v_uint8_8 v_uint8_8_eq(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return (v_uint8_8)(a==b);}
NI static v_uint8_8 v_uint8_8_gt(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return (v_uint8_8)(a>b);}
NI static v_uint8_8 v_uint8_8_ge(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return (v_uint8_8)(a>=b);}
NI static v_uint8_8 v_uint8_8_eq0(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return (v_uint8_8)(a==0);}
NI static v_uint8_8 v_uint8_8_lt0(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return (v_uint8_8)(a<0);}
NI static v_uint8_8 v_uint8_8_le0(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return (v_uint8_8)(a<=0);}
NI static v_uint8_8 v_uint8_8_gt0(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return (v_uint8_8)(a>0);}
NI static v_uint8_8 v_uint8_8_tst(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return (v_uint8_8)((a&b)!=0);}
NI static v_uint8_8 v_uint8_8_max(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_elementwise_max(a,b);}
NI static v_uint8_8 v_uint8_8_min(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_elementwise_min(a,b);}
NI static v_uint8_8 v_uint8_8_adds(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_elementwise_add_sat(a,b);}
NI static v_uint8_8 v_uint8_8_subs(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_elementwise_sub_sat(a,b);}
NI static v_uint8_8 v_uint8_8_rbit(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_elementwise_bitreverse(a);}
NI static v_uint8_8 v_uint8_8_shl3(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return a<<3;}
NI static v_uint8_8 v_uint8_8_shr3(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return a>>3;}
NI static v_uint8_8 v_uint8_8_ssra(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return a+(b>>5);}
NI static v_uint8_8 v_uint8_8_sli(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return (a&((uint8_t)7))|(b<<3);}
NI static v_uint8_8 v_uint8_8_shlv(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return a<<(b&7);}
NI static v_uint8_8 v_uint8_8_shrv(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return a>>(b&7);}
NI static v_uint8_8 v_uint8_8_addp1(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return a+((v_uint8_8){}+1);}
NI static v_uint8_8 v_uint8_8_sum(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return ((v_uint8_8){})+__builtin_reduce_add(a);}
NI static v_uint8_8 v_uint8_8_rmax(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return ((v_uint8_8){})+__builtin_reduce_max(a);}
NI static v_uint8_8 v_uint8_8_rmin(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return ((v_uint8_8){})+__builtin_reduce_min(a);}
NI static v_uint8_8 v_uint8_8_dup(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return ((v_uint8_8){})+a[7];}
NI static v_uint8_8 v_uint8_8_ins(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return ({v_uint8_8 r=a;r[4]=b[0];r[0]=c[7];r;});}
NI static v_uint8_8 v_uint8_8_insg(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return ({v_uint8_8 r=a;r[7]=((uint8_t)(a[0]*3+1));r;});}
NI static v_uint8_8 v_uint8_8_shr1top(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return a>>7;}
NI static v_uint8_8 v_uint8_8_hadd(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return (a>>1)+(b>>1);}
NI static v_uint8_8 v_uint8_8_shuf0(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,0,2,4,6,8,10,12,14);}
NI static v_uint8_8 v_uint8_8_shuf1(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,1,3,5,7,9,11,13,15);}
NI static v_uint8_8 v_uint8_8_shuf2(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,0,8,1,9,2,10,3,11);}
NI static v_uint8_8 v_uint8_8_shuf3(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,4,12,5,13,6,14,7,15);}
NI static v_uint8_8 v_uint8_8_shuf4(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,0,8,2,10,4,12,6,14);}
NI static v_uint8_8 v_uint8_8_shuf5(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,1,9,3,11,5,13,7,15);}
NI static v_uint8_8 v_uint8_8_shuf6(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,7,6,5,4,3,2,1,0);}
NI static v_uint8_8 v_uint8_8_shuf7(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,1,0,3,2,5,4,7,6);}
NI static v_uint8_8 v_uint8_8_shuf8(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,1,2,3,4,5,6,7,8);}
NI static v_uint8_8 v_uint8_8_shuf9(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,7,8,9,10,11,12,13,14);}
NI static v_uint8_8 v_uint8_8_shuf10(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,1,1,1,1,1,1,1,1);}
NI static v_uint8_8 v_uint8_8_shuf11(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,4,3,11,0,2,6,12,4);}
NI static v_uint8_8 v_uint8_8_shuf12(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,8,11,11,15,3,3,15,14);}
NI static v_uint8_8 v_uint8_8_shuf13(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,15,15,9,2,4,3,10,8);}
NI static v_uint8_8 v_uint8_8_shuf14(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,15,5,0,6,11,4,0,9);}
NI static v_uint8_8 v_uint8_8_shuf15(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,2,8,11,5,11,7,10,7);}
NI static v_uint8_8 v_uint8_8_shuf16(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_shufflevector(a,b,6,7,12,7,6,15,11,0);}
typedef uint8_t v_uint8_16 __attribute__((vector_size(16)));
NI static v_uint8_16 v_uint8_16_add(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return a+b;}
NI static v_uint8_16 v_uint8_16_sub(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return a-b;}
NI static v_uint8_16 v_uint8_16_mul(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return a*b;}
NI static v_uint8_16 v_uint8_16_and(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return a&b;}
NI static v_uint8_16 v_uint8_16_bic(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return a&~b;}
NI static v_uint8_16 v_uint8_16_orn(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return a|~b;}
NI static v_uint8_16 v_uint8_16_eor(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return a^b;}
NI static v_uint8_16 v_uint8_16_bsl(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return (a&b)|(~a&c);}
NI static v_uint8_16 v_uint8_16_bit(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return (a&~c)|(b&c);}
NI static v_uint8_16 v_uint8_16_mla(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return a+b*c;}
NI static v_uint8_16 v_uint8_16_mls(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return a-b*c;}
NI static v_uint8_16 v_uint8_16_neg(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return -a;}
NI static v_uint8_16 v_uint8_16_not(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return ~a;}
NI static v_uint8_16 v_uint8_16_eq(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return (v_uint8_16)(a==b);}
NI static v_uint8_16 v_uint8_16_gt(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return (v_uint8_16)(a>b);}
NI static v_uint8_16 v_uint8_16_ge(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return (v_uint8_16)(a>=b);}
NI static v_uint8_16 v_uint8_16_eq0(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return (v_uint8_16)(a==0);}
NI static v_uint8_16 v_uint8_16_lt0(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return (v_uint8_16)(a<0);}
NI static v_uint8_16 v_uint8_16_le0(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return (v_uint8_16)(a<=0);}
NI static v_uint8_16 v_uint8_16_gt0(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return (v_uint8_16)(a>0);}
NI static v_uint8_16 v_uint8_16_tst(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return (v_uint8_16)((a&b)!=0);}
NI static v_uint8_16 v_uint8_16_max(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_elementwise_max(a,b);}
NI static v_uint8_16 v_uint8_16_min(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_elementwise_min(a,b);}
NI static v_uint8_16 v_uint8_16_adds(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_elementwise_add_sat(a,b);}
NI static v_uint8_16 v_uint8_16_subs(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_elementwise_sub_sat(a,b);}
NI static v_uint8_16 v_uint8_16_rbit(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_elementwise_bitreverse(a);}
NI static v_uint8_16 v_uint8_16_shl3(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return a<<3;}
NI static v_uint8_16 v_uint8_16_shr3(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return a>>3;}
NI static v_uint8_16 v_uint8_16_ssra(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return a+(b>>5);}
NI static v_uint8_16 v_uint8_16_sli(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return (a&((uint8_t)7))|(b<<3);}
NI static v_uint8_16 v_uint8_16_shlv(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return a<<(b&7);}
NI static v_uint8_16 v_uint8_16_shrv(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return a>>(b&7);}
NI static v_uint8_16 v_uint8_16_addp1(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return a+((v_uint8_16){}+1);}
NI static v_uint8_16 v_uint8_16_sum(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return ((v_uint8_16){})+__builtin_reduce_add(a);}
NI static v_uint8_16 v_uint8_16_rmax(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return ((v_uint8_16){})+__builtin_reduce_max(a);}
NI static v_uint8_16 v_uint8_16_rmin(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return ((v_uint8_16){})+__builtin_reduce_min(a);}
NI static v_uint8_16 v_uint8_16_dup(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return ((v_uint8_16){})+a[15];}
NI static v_uint8_16 v_uint8_16_ins(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return ({v_uint8_16 r=a;r[8]=b[0];r[0]=c[15];r;});}
NI static v_uint8_16 v_uint8_16_insg(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return ({v_uint8_16 r=a;r[15]=((uint8_t)(a[0]*3+1));r;});}
NI static v_uint8_16 v_uint8_16_shr1top(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return a>>7;}
NI static v_uint8_16 v_uint8_16_hadd(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return (a>>1)+(b>>1);}
NI static v_uint8_16 v_uint8_16_shuf0(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,0,2,4,6,8,10,12,14,16,18,20,22,24,26,28,30);}
NI static v_uint8_16 v_uint8_16_shuf1(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,1,3,5,7,9,11,13,15,17,19,21,23,25,27,29,31);}
NI static v_uint8_16 v_uint8_16_shuf2(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,0,16,1,17,2,18,3,19,4,20,5,21,6,22,7,23);}
NI static v_uint8_16 v_uint8_16_shuf3(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,8,24,9,25,10,26,11,27,12,28,13,29,14,30,15,31);}
NI static v_uint8_16 v_uint8_16_shuf4(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,0,16,2,18,4,20,6,22,8,24,10,26,12,28,14,30);}
NI static v_uint8_16 v_uint8_16_shuf5(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,1,17,3,19,5,21,7,23,9,25,11,27,13,29,15,31);}
NI static v_uint8_16 v_uint8_16_shuf6(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,15,14,13,12,11,10,9,8,7,6,5,4,3,2,1,0);}
NI static v_uint8_16 v_uint8_16_shuf7(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,1,0,3,2,5,4,7,6,9,8,11,10,13,12,15,14);}
NI static v_uint8_16 v_uint8_16_shuf8(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16);}
NI static v_uint8_16 v_uint8_16_shuf9(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30);}
NI static v_uint8_16 v_uint8_16_shuf10(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1);}
NI static v_uint8_16 v_uint8_16_shuf11(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,1,17,30,16,12,22,28,22,23,5,14,6,14,30,12,21);}
NI static v_uint8_16 v_uint8_16_shuf12(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,13,30,0,30,22,5,7,24,12,30,11,27,21,5,25,29);}
NI static v_uint8_16 v_uint8_16_shuf13(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,25,5,10,10,8,1,9,29,9,30,22,9,8,1,0,6);}
NI static v_uint8_16 v_uint8_16_shuf14(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,8,27,12,13,1,16,13,18,15,20,16,26,8,3,22,29);}
NI static v_uint8_16 v_uint8_16_shuf15(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,26,8,9,1,28,11,0,9,11,9,30,7,3,20,30,6);}
NI static v_uint8_16 v_uint8_16_shuf16(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_shufflevector(a,b,3,15,12,17,2,6,28,1,4,28,20,12,17,28,30,15);}
typedef int16_t v_int16_8 __attribute__((vector_size(8)));
NI static v_int16_8 v_int16_8_add(v_int16_8 a,v_int16_8 b,v_int16_8 c){return a+b;}
NI static v_int16_8 v_int16_8_sub(v_int16_8 a,v_int16_8 b,v_int16_8 c){return a-b;}
NI static v_int16_8 v_int16_8_mul(v_int16_8 a,v_int16_8 b,v_int16_8 c){return a*b;}
NI static v_int16_8 v_int16_8_and(v_int16_8 a,v_int16_8 b,v_int16_8 c){return a&b;}
NI static v_int16_8 v_int16_8_bic(v_int16_8 a,v_int16_8 b,v_int16_8 c){return a&~b;}
NI static v_int16_8 v_int16_8_orn(v_int16_8 a,v_int16_8 b,v_int16_8 c){return a|~b;}
NI static v_int16_8 v_int16_8_eor(v_int16_8 a,v_int16_8 b,v_int16_8 c){return a^b;}
NI static v_int16_8 v_int16_8_bsl(v_int16_8 a,v_int16_8 b,v_int16_8 c){return (a&b)|(~a&c);}
NI static v_int16_8 v_int16_8_bit(v_int16_8 a,v_int16_8 b,v_int16_8 c){return (a&~c)|(b&c);}
NI static v_int16_8 v_int16_8_mla(v_int16_8 a,v_int16_8 b,v_int16_8 c){return a+b*c;}
NI static v_int16_8 v_int16_8_mls(v_int16_8 a,v_int16_8 b,v_int16_8 c){return a-b*c;}
NI static v_int16_8 v_int16_8_neg(v_int16_8 a,v_int16_8 b,v_int16_8 c){return -a;}
NI static v_int16_8 v_int16_8_not(v_int16_8 a,v_int16_8 b,v_int16_8 c){return ~a;}
NI static v_int16_8 v_int16_8_eq(v_int16_8 a,v_int16_8 b,v_int16_8 c){return (v_int16_8)(a==b);}
NI static v_int16_8 v_int16_8_gt(v_int16_8 a,v_int16_8 b,v_int16_8 c){return (v_int16_8)(a>b);}
NI static v_int16_8 v_int16_8_ge(v_int16_8 a,v_int16_8 b,v_int16_8 c){return (v_int16_8)(a>=b);}
NI static v_int16_8 v_int16_8_eq0(v_int16_8 a,v_int16_8 b,v_int16_8 c){return (v_int16_8)(a==0);}
NI static v_int16_8 v_int16_8_lt0(v_int16_8 a,v_int16_8 b,v_int16_8 c){return (v_int16_8)(a<0);}
NI static v_int16_8 v_int16_8_le0(v_int16_8 a,v_int16_8 b,v_int16_8 c){return (v_int16_8)(a<=0);}
NI static v_int16_8 v_int16_8_gt0(v_int16_8 a,v_int16_8 b,v_int16_8 c){return (v_int16_8)(a>0);}
NI static v_int16_8 v_int16_8_tst(v_int16_8 a,v_int16_8 b,v_int16_8 c){return (v_int16_8)((a&b)!=0);}
NI static v_int16_8 v_int16_8_max(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_elementwise_max(a,b);}
NI static v_int16_8 v_int16_8_min(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_elementwise_min(a,b);}
NI static v_int16_8 v_int16_8_adds(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_elementwise_add_sat(a,b);}
NI static v_int16_8 v_int16_8_subs(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_elementwise_sub_sat(a,b);}
NI static v_int16_8 v_int16_8_rbit(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_elementwise_bitreverse(a);}
NI static v_int16_8 v_int16_8_shl3(v_int16_8 a,v_int16_8 b,v_int16_8 c){return a<<3;}
NI static v_int16_8 v_int16_8_shr3(v_int16_8 a,v_int16_8 b,v_int16_8 c){return a>>3;}
NI static v_int16_8 v_int16_8_ssra(v_int16_8 a,v_int16_8 b,v_int16_8 c){return a+(b>>5);}
NI static v_int16_8 v_int16_8_sli(v_int16_8 a,v_int16_8 b,v_int16_8 c){return (a&((int16_t)7))|(b<<3);}
NI static v_int16_8 v_int16_8_shlv(v_int16_8 a,v_int16_8 b,v_int16_8 c){return a<<(b&15);}
NI static v_int16_8 v_int16_8_shrv(v_int16_8 a,v_int16_8 b,v_int16_8 c){return a>>(b&15);}
NI static v_int16_8 v_int16_8_addp1(v_int16_8 a,v_int16_8 b,v_int16_8 c){return a+((v_int16_8){}+1);}
NI static v_int16_8 v_int16_8_sum(v_int16_8 a,v_int16_8 b,v_int16_8 c){return ((v_int16_8){})+__builtin_reduce_add(a);}
NI static v_int16_8 v_int16_8_rmax(v_int16_8 a,v_int16_8 b,v_int16_8 c){return ((v_int16_8){})+__builtin_reduce_max(a);}
NI static v_int16_8 v_int16_8_rmin(v_int16_8 a,v_int16_8 b,v_int16_8 c){return ((v_int16_8){})+__builtin_reduce_min(a);}
NI static v_int16_8 v_int16_8_dup(v_int16_8 a,v_int16_8 b,v_int16_8 c){return ((v_int16_8){})+a[3];}
NI static v_int16_8 v_int16_8_ins(v_int16_8 a,v_int16_8 b,v_int16_8 c){return ({v_int16_8 r=a;r[2]=b[0];r[0]=c[3];r;});}
NI static v_int16_8 v_int16_8_insg(v_int16_8 a,v_int16_8 b,v_int16_8 c){return ({v_int16_8 r=a;r[3]=((int16_t)(a[0]*3+1));r;});}
NI static v_int16_8 v_int16_8_shr1top(v_int16_8 a,v_int16_8 b,v_int16_8 c){return a>>15;}
NI static v_int16_8 v_int16_8_hadd(v_int16_8 a,v_int16_8 b,v_int16_8 c){return (a>>1)+(b>>1);}
NI static v_int16_8 v_int16_8_abs(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_elementwise_abs(a);}
NI static v_int16_8 v_int16_8_shuf0(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,0,2,4,6);}
NI static v_int16_8 v_int16_8_shuf1(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,1,3,5,7);}
NI static v_int16_8 v_int16_8_shuf2(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,0,4,1,5);}
NI static v_int16_8 v_int16_8_shuf3(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,2,6,3,7);}
NI static v_int16_8 v_int16_8_shuf4(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,0,4,2,6);}
NI static v_int16_8 v_int16_8_shuf5(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,1,5,3,7);}
NI static v_int16_8 v_int16_8_shuf6(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,3,2,1,0);}
NI static v_int16_8 v_int16_8_shuf7(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,1,0,3,2);}
NI static v_int16_8 v_int16_8_shuf8(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,1,2,3,4);}
NI static v_int16_8 v_int16_8_shuf9(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,3,4,5,6);}
NI static v_int16_8 v_int16_8_shuf10(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,1,1,1,1);}
NI static v_int16_8 v_int16_8_shuf11(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,4,3,7,2);}
NI static v_int16_8 v_int16_8_shuf12(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,6,1,6,7);}
NI static v_int16_8 v_int16_8_shuf13(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,5,1,3,6);}
NI static v_int16_8 v_int16_8_shuf14(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,1,3,4,1);}
NI static v_int16_8 v_int16_8_shuf15(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,2,5,2,4);}
NI static v_int16_8 v_int16_8_shuf16(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_shufflevector(a,b,2,7,3,1);}
typedef int16_t v_int16_16 __attribute__((vector_size(16)));
NI static v_int16_16 v_int16_16_add(v_int16_16 a,v_int16_16 b,v_int16_16 c){return a+b;}
NI static v_int16_16 v_int16_16_sub(v_int16_16 a,v_int16_16 b,v_int16_16 c){return a-b;}
NI static v_int16_16 v_int16_16_mul(v_int16_16 a,v_int16_16 b,v_int16_16 c){return a*b;}
NI static v_int16_16 v_int16_16_and(v_int16_16 a,v_int16_16 b,v_int16_16 c){return a&b;}
NI static v_int16_16 v_int16_16_bic(v_int16_16 a,v_int16_16 b,v_int16_16 c){return a&~b;}
NI static v_int16_16 v_int16_16_orn(v_int16_16 a,v_int16_16 b,v_int16_16 c){return a|~b;}
NI static v_int16_16 v_int16_16_eor(v_int16_16 a,v_int16_16 b,v_int16_16 c){return a^b;}
NI static v_int16_16 v_int16_16_bsl(v_int16_16 a,v_int16_16 b,v_int16_16 c){return (a&b)|(~a&c);}
NI static v_int16_16 v_int16_16_bit(v_int16_16 a,v_int16_16 b,v_int16_16 c){return (a&~c)|(b&c);}
NI static v_int16_16 v_int16_16_mla(v_int16_16 a,v_int16_16 b,v_int16_16 c){return a+b*c;}
NI static v_int16_16 v_int16_16_mls(v_int16_16 a,v_int16_16 b,v_int16_16 c){return a-b*c;}
NI static v_int16_16 v_int16_16_neg(v_int16_16 a,v_int16_16 b,v_int16_16 c){return -a;}
NI static v_int16_16 v_int16_16_not(v_int16_16 a,v_int16_16 b,v_int16_16 c){return ~a;}
NI static v_int16_16 v_int16_16_eq(v_int16_16 a,v_int16_16 b,v_int16_16 c){return (v_int16_16)(a==b);}
NI static v_int16_16 v_int16_16_gt(v_int16_16 a,v_int16_16 b,v_int16_16 c){return (v_int16_16)(a>b);}
NI static v_int16_16 v_int16_16_ge(v_int16_16 a,v_int16_16 b,v_int16_16 c){return (v_int16_16)(a>=b);}
NI static v_int16_16 v_int16_16_eq0(v_int16_16 a,v_int16_16 b,v_int16_16 c){return (v_int16_16)(a==0);}
NI static v_int16_16 v_int16_16_lt0(v_int16_16 a,v_int16_16 b,v_int16_16 c){return (v_int16_16)(a<0);}
NI static v_int16_16 v_int16_16_le0(v_int16_16 a,v_int16_16 b,v_int16_16 c){return (v_int16_16)(a<=0);}
NI static v_int16_16 v_int16_16_gt0(v_int16_16 a,v_int16_16 b,v_int16_16 c){return (v_int16_16)(a>0);}
NI static v_int16_16 v_int16_16_tst(v_int16_16 a,v_int16_16 b,v_int16_16 c){return (v_int16_16)((a&b)!=0);}
NI static v_int16_16 v_int16_16_max(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_elementwise_max(a,b);}
NI static v_int16_16 v_int16_16_min(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_elementwise_min(a,b);}
NI static v_int16_16 v_int16_16_adds(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_elementwise_add_sat(a,b);}
NI static v_int16_16 v_int16_16_subs(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_elementwise_sub_sat(a,b);}
NI static v_int16_16 v_int16_16_rbit(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_elementwise_bitreverse(a);}
NI static v_int16_16 v_int16_16_shl3(v_int16_16 a,v_int16_16 b,v_int16_16 c){return a<<3;}
NI static v_int16_16 v_int16_16_shr3(v_int16_16 a,v_int16_16 b,v_int16_16 c){return a>>3;}
NI static v_int16_16 v_int16_16_ssra(v_int16_16 a,v_int16_16 b,v_int16_16 c){return a+(b>>5);}
NI static v_int16_16 v_int16_16_sli(v_int16_16 a,v_int16_16 b,v_int16_16 c){return (a&((int16_t)7))|(b<<3);}
NI static v_int16_16 v_int16_16_shlv(v_int16_16 a,v_int16_16 b,v_int16_16 c){return a<<(b&15);}
NI static v_int16_16 v_int16_16_shrv(v_int16_16 a,v_int16_16 b,v_int16_16 c){return a>>(b&15);}
NI static v_int16_16 v_int16_16_addp1(v_int16_16 a,v_int16_16 b,v_int16_16 c){return a+((v_int16_16){}+1);}
NI static v_int16_16 v_int16_16_sum(v_int16_16 a,v_int16_16 b,v_int16_16 c){return ((v_int16_16){})+__builtin_reduce_add(a);}
NI static v_int16_16 v_int16_16_rmax(v_int16_16 a,v_int16_16 b,v_int16_16 c){return ((v_int16_16){})+__builtin_reduce_max(a);}
NI static v_int16_16 v_int16_16_rmin(v_int16_16 a,v_int16_16 b,v_int16_16 c){return ((v_int16_16){})+__builtin_reduce_min(a);}
NI static v_int16_16 v_int16_16_dup(v_int16_16 a,v_int16_16 b,v_int16_16 c){return ((v_int16_16){})+a[7];}
NI static v_int16_16 v_int16_16_ins(v_int16_16 a,v_int16_16 b,v_int16_16 c){return ({v_int16_16 r=a;r[4]=b[0];r[0]=c[7];r;});}
NI static v_int16_16 v_int16_16_insg(v_int16_16 a,v_int16_16 b,v_int16_16 c){return ({v_int16_16 r=a;r[7]=((int16_t)(a[0]*3+1));r;});}
NI static v_int16_16 v_int16_16_shr1top(v_int16_16 a,v_int16_16 b,v_int16_16 c){return a>>15;}
NI static v_int16_16 v_int16_16_hadd(v_int16_16 a,v_int16_16 b,v_int16_16 c){return (a>>1)+(b>>1);}
NI static v_int16_16 v_int16_16_abs(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_elementwise_abs(a);}
NI static v_int16_16 v_int16_16_shuf0(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,0,2,4,6,8,10,12,14);}
NI static v_int16_16 v_int16_16_shuf1(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,1,3,5,7,9,11,13,15);}
NI static v_int16_16 v_int16_16_shuf2(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,0,8,1,9,2,10,3,11);}
NI static v_int16_16 v_int16_16_shuf3(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,4,12,5,13,6,14,7,15);}
NI static v_int16_16 v_int16_16_shuf4(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,0,8,2,10,4,12,6,14);}
NI static v_int16_16 v_int16_16_shuf5(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,1,9,3,11,5,13,7,15);}
NI static v_int16_16 v_int16_16_shuf6(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,7,6,5,4,3,2,1,0);}
NI static v_int16_16 v_int16_16_shuf7(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,1,0,3,2,5,4,7,6);}
NI static v_int16_16 v_int16_16_shuf8(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,1,2,3,4,5,6,7,8);}
NI static v_int16_16 v_int16_16_shuf9(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,7,8,9,10,11,12,13,14);}
NI static v_int16_16 v_int16_16_shuf10(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,1,1,1,1,1,1,1,1);}
NI static v_int16_16 v_int16_16_shuf11(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,12,15,5,7,5,13,12,10);}
NI static v_int16_16 v_int16_16_shuf12(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,13,6,11,10,2,11,0,10);}
NI static v_int16_16 v_int16_16_shuf13(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,14,14,0,12,10,9,2,3);}
NI static v_int16_16 v_int16_16_shuf14(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,7,3,2,8,8,1,5,8);}
NI static v_int16_16 v_int16_16_shuf15(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,4,13,8,12,4,15,10,2);}
NI static v_int16_16 v_int16_16_shuf16(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_shufflevector(a,b,8,1,5,13,2,8,0,2);}
typedef uint16_t v_uint16_8 __attribute__((vector_size(8)));
NI static v_uint16_8 v_uint16_8_add(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return a+b;}
NI static v_uint16_8 v_uint16_8_sub(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return a-b;}
NI static v_uint16_8 v_uint16_8_mul(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return a*b;}
NI static v_uint16_8 v_uint16_8_and(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return a&b;}
NI static v_uint16_8 v_uint16_8_bic(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return a&~b;}
NI static v_uint16_8 v_uint16_8_orn(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return a|~b;}
NI static v_uint16_8 v_uint16_8_eor(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return a^b;}
NI static v_uint16_8 v_uint16_8_bsl(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return (a&b)|(~a&c);}
NI static v_uint16_8 v_uint16_8_bit(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return (a&~c)|(b&c);}
NI static v_uint16_8 v_uint16_8_mla(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return a+b*c;}
NI static v_uint16_8 v_uint16_8_mls(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return a-b*c;}
NI static v_uint16_8 v_uint16_8_neg(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return -a;}
NI static v_uint16_8 v_uint16_8_not(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return ~a;}
NI static v_uint16_8 v_uint16_8_eq(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return (v_uint16_8)(a==b);}
NI static v_uint16_8 v_uint16_8_gt(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return (v_uint16_8)(a>b);}
NI static v_uint16_8 v_uint16_8_ge(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return (v_uint16_8)(a>=b);}
NI static v_uint16_8 v_uint16_8_eq0(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return (v_uint16_8)(a==0);}
NI static v_uint16_8 v_uint16_8_lt0(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return (v_uint16_8)(a<0);}
NI static v_uint16_8 v_uint16_8_le0(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return (v_uint16_8)(a<=0);}
NI static v_uint16_8 v_uint16_8_gt0(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return (v_uint16_8)(a>0);}
NI static v_uint16_8 v_uint16_8_tst(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return (v_uint16_8)((a&b)!=0);}
NI static v_uint16_8 v_uint16_8_max(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_elementwise_max(a,b);}
NI static v_uint16_8 v_uint16_8_min(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_elementwise_min(a,b);}
NI static v_uint16_8 v_uint16_8_adds(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_elementwise_add_sat(a,b);}
NI static v_uint16_8 v_uint16_8_subs(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_elementwise_sub_sat(a,b);}
NI static v_uint16_8 v_uint16_8_rbit(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_elementwise_bitreverse(a);}
NI static v_uint16_8 v_uint16_8_shl3(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return a<<3;}
NI static v_uint16_8 v_uint16_8_shr3(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return a>>3;}
NI static v_uint16_8 v_uint16_8_ssra(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return a+(b>>5);}
NI static v_uint16_8 v_uint16_8_sli(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return (a&((uint16_t)7))|(b<<3);}
NI static v_uint16_8 v_uint16_8_shlv(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return a<<(b&15);}
NI static v_uint16_8 v_uint16_8_shrv(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return a>>(b&15);}
NI static v_uint16_8 v_uint16_8_addp1(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return a+((v_uint16_8){}+1);}
NI static v_uint16_8 v_uint16_8_sum(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return ((v_uint16_8){})+__builtin_reduce_add(a);}
NI static v_uint16_8 v_uint16_8_rmax(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return ((v_uint16_8){})+__builtin_reduce_max(a);}
NI static v_uint16_8 v_uint16_8_rmin(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return ((v_uint16_8){})+__builtin_reduce_min(a);}
NI static v_uint16_8 v_uint16_8_dup(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return ((v_uint16_8){})+a[3];}
NI static v_uint16_8 v_uint16_8_ins(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return ({v_uint16_8 r=a;r[2]=b[0];r[0]=c[3];r;});}
NI static v_uint16_8 v_uint16_8_insg(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return ({v_uint16_8 r=a;r[3]=((uint16_t)(a[0]*3+1));r;});}
NI static v_uint16_8 v_uint16_8_shr1top(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return a>>15;}
NI static v_uint16_8 v_uint16_8_hadd(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return (a>>1)+(b>>1);}
NI static v_uint16_8 v_uint16_8_shuf0(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,0,2,4,6);}
NI static v_uint16_8 v_uint16_8_shuf1(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,1,3,5,7);}
NI static v_uint16_8 v_uint16_8_shuf2(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,0,4,1,5);}
NI static v_uint16_8 v_uint16_8_shuf3(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,2,6,3,7);}
NI static v_uint16_8 v_uint16_8_shuf4(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,0,4,2,6);}
NI static v_uint16_8 v_uint16_8_shuf5(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,1,5,3,7);}
NI static v_uint16_8 v_uint16_8_shuf6(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,3,2,1,0);}
NI static v_uint16_8 v_uint16_8_shuf7(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,1,0,3,2);}
NI static v_uint16_8 v_uint16_8_shuf8(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,1,2,3,4);}
NI static v_uint16_8 v_uint16_8_shuf9(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,3,4,5,6);}
NI static v_uint16_8 v_uint16_8_shuf10(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,1,1,1,1);}
NI static v_uint16_8 v_uint16_8_shuf11(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,4,1,3,1);}
NI static v_uint16_8 v_uint16_8_shuf12(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,4,1,7,0);}
NI static v_uint16_8 v_uint16_8_shuf13(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,5,6,4,2);}
NI static v_uint16_8 v_uint16_8_shuf14(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,0,3,1,2);}
NI static v_uint16_8 v_uint16_8_shuf15(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,4,0,2,3);}
NI static v_uint16_8 v_uint16_8_shuf16(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_shufflevector(a,b,4,4,3,4);}
typedef uint16_t v_uint16_16 __attribute__((vector_size(16)));
NI static v_uint16_16 v_uint16_16_add(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return a+b;}
NI static v_uint16_16 v_uint16_16_sub(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return a-b;}
NI static v_uint16_16 v_uint16_16_mul(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return a*b;}
NI static v_uint16_16 v_uint16_16_and(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return a&b;}
NI static v_uint16_16 v_uint16_16_bic(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return a&~b;}
NI static v_uint16_16 v_uint16_16_orn(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return a|~b;}
NI static v_uint16_16 v_uint16_16_eor(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return a^b;}
NI static v_uint16_16 v_uint16_16_bsl(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return (a&b)|(~a&c);}
NI static v_uint16_16 v_uint16_16_bit(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return (a&~c)|(b&c);}
NI static v_uint16_16 v_uint16_16_mla(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return a+b*c;}
NI static v_uint16_16 v_uint16_16_mls(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return a-b*c;}
NI static v_uint16_16 v_uint16_16_neg(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return -a;}
NI static v_uint16_16 v_uint16_16_not(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return ~a;}
NI static v_uint16_16 v_uint16_16_eq(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return (v_uint16_16)(a==b);}
NI static v_uint16_16 v_uint16_16_gt(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return (v_uint16_16)(a>b);}
NI static v_uint16_16 v_uint16_16_ge(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return (v_uint16_16)(a>=b);}
NI static v_uint16_16 v_uint16_16_eq0(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return (v_uint16_16)(a==0);}
NI static v_uint16_16 v_uint16_16_lt0(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return (v_uint16_16)(a<0);}
NI static v_uint16_16 v_uint16_16_le0(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return (v_uint16_16)(a<=0);}
NI static v_uint16_16 v_uint16_16_gt0(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return (v_uint16_16)(a>0);}
NI static v_uint16_16 v_uint16_16_tst(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return (v_uint16_16)((a&b)!=0);}
NI static v_uint16_16 v_uint16_16_max(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_elementwise_max(a,b);}
NI static v_uint16_16 v_uint16_16_min(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_elementwise_min(a,b);}
NI static v_uint16_16 v_uint16_16_adds(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_elementwise_add_sat(a,b);}
NI static v_uint16_16 v_uint16_16_subs(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_elementwise_sub_sat(a,b);}
NI static v_uint16_16 v_uint16_16_rbit(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_elementwise_bitreverse(a);}
NI static v_uint16_16 v_uint16_16_shl3(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return a<<3;}
NI static v_uint16_16 v_uint16_16_shr3(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return a>>3;}
NI static v_uint16_16 v_uint16_16_ssra(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return a+(b>>5);}
NI static v_uint16_16 v_uint16_16_sli(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return (a&((uint16_t)7))|(b<<3);}
NI static v_uint16_16 v_uint16_16_shlv(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return a<<(b&15);}
NI static v_uint16_16 v_uint16_16_shrv(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return a>>(b&15);}
NI static v_uint16_16 v_uint16_16_addp1(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return a+((v_uint16_16){}+1);}
NI static v_uint16_16 v_uint16_16_sum(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return ((v_uint16_16){})+__builtin_reduce_add(a);}
NI static v_uint16_16 v_uint16_16_rmax(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return ((v_uint16_16){})+__builtin_reduce_max(a);}
NI static v_uint16_16 v_uint16_16_rmin(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return ((v_uint16_16){})+__builtin_reduce_min(a);}
NI static v_uint16_16 v_uint16_16_dup(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return ((v_uint16_16){})+a[7];}
NI static v_uint16_16 v_uint16_16_ins(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return ({v_uint16_16 r=a;r[4]=b[0];r[0]=c[7];r;});}
NI static v_uint16_16 v_uint16_16_insg(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return ({v_uint16_16 r=a;r[7]=((uint16_t)(a[0]*3+1));r;});}
NI static v_uint16_16 v_uint16_16_shr1top(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return a>>15;}
NI static v_uint16_16 v_uint16_16_hadd(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return (a>>1)+(b>>1);}
NI static v_uint16_16 v_uint16_16_shuf0(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,0,2,4,6,8,10,12,14);}
NI static v_uint16_16 v_uint16_16_shuf1(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,1,3,5,7,9,11,13,15);}
NI static v_uint16_16 v_uint16_16_shuf2(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,0,8,1,9,2,10,3,11);}
NI static v_uint16_16 v_uint16_16_shuf3(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,4,12,5,13,6,14,7,15);}
NI static v_uint16_16 v_uint16_16_shuf4(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,0,8,2,10,4,12,6,14);}
NI static v_uint16_16 v_uint16_16_shuf5(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,1,9,3,11,5,13,7,15);}
NI static v_uint16_16 v_uint16_16_shuf6(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,7,6,5,4,3,2,1,0);}
NI static v_uint16_16 v_uint16_16_shuf7(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,1,0,3,2,5,4,7,6);}
NI static v_uint16_16 v_uint16_16_shuf8(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,1,2,3,4,5,6,7,8);}
NI static v_uint16_16 v_uint16_16_shuf9(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,7,8,9,10,11,12,13,14);}
NI static v_uint16_16 v_uint16_16_shuf10(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,1,1,1,1,1,1,1,1);}
NI static v_uint16_16 v_uint16_16_shuf11(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,14,5,8,11,0,8,1,0);}
NI static v_uint16_16 v_uint16_16_shuf12(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,0,6,15,7,14,3,13,15);}
NI static v_uint16_16 v_uint16_16_shuf13(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,12,9,6,7,10,6,4,12);}
NI static v_uint16_16 v_uint16_16_shuf14(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,11,1,4,0,2,8,13,5);}
NI static v_uint16_16 v_uint16_16_shuf15(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,1,2,12,9,7,9,1,14);}
NI static v_uint16_16 v_uint16_16_shuf16(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_shufflevector(a,b,5,5,8,14,0,8,11,10);}
typedef int32_t v_int32_8 __attribute__((vector_size(8)));
NI static v_int32_8 v_int32_8_add(v_int32_8 a,v_int32_8 b,v_int32_8 c){return a+b;}
NI static v_int32_8 v_int32_8_sub(v_int32_8 a,v_int32_8 b,v_int32_8 c){return a-b;}
NI static v_int32_8 v_int32_8_mul(v_int32_8 a,v_int32_8 b,v_int32_8 c){return a*b;}
NI static v_int32_8 v_int32_8_and(v_int32_8 a,v_int32_8 b,v_int32_8 c){return a&b;}
NI static v_int32_8 v_int32_8_bic(v_int32_8 a,v_int32_8 b,v_int32_8 c){return a&~b;}
NI static v_int32_8 v_int32_8_orn(v_int32_8 a,v_int32_8 b,v_int32_8 c){return a|~b;}
NI static v_int32_8 v_int32_8_eor(v_int32_8 a,v_int32_8 b,v_int32_8 c){return a^b;}
NI static v_int32_8 v_int32_8_bsl(v_int32_8 a,v_int32_8 b,v_int32_8 c){return (a&b)|(~a&c);}
NI static v_int32_8 v_int32_8_bit(v_int32_8 a,v_int32_8 b,v_int32_8 c){return (a&~c)|(b&c);}
NI static v_int32_8 v_int32_8_mla(v_int32_8 a,v_int32_8 b,v_int32_8 c){return a+b*c;}
NI static v_int32_8 v_int32_8_mls(v_int32_8 a,v_int32_8 b,v_int32_8 c){return a-b*c;}
NI static v_int32_8 v_int32_8_neg(v_int32_8 a,v_int32_8 b,v_int32_8 c){return -a;}
NI static v_int32_8 v_int32_8_not(v_int32_8 a,v_int32_8 b,v_int32_8 c){return ~a;}
NI static v_int32_8 v_int32_8_eq(v_int32_8 a,v_int32_8 b,v_int32_8 c){return (v_int32_8)(a==b);}
NI static v_int32_8 v_int32_8_gt(v_int32_8 a,v_int32_8 b,v_int32_8 c){return (v_int32_8)(a>b);}
NI static v_int32_8 v_int32_8_ge(v_int32_8 a,v_int32_8 b,v_int32_8 c){return (v_int32_8)(a>=b);}
NI static v_int32_8 v_int32_8_eq0(v_int32_8 a,v_int32_8 b,v_int32_8 c){return (v_int32_8)(a==0);}
NI static v_int32_8 v_int32_8_lt0(v_int32_8 a,v_int32_8 b,v_int32_8 c){return (v_int32_8)(a<0);}
NI static v_int32_8 v_int32_8_le0(v_int32_8 a,v_int32_8 b,v_int32_8 c){return (v_int32_8)(a<=0);}
NI static v_int32_8 v_int32_8_gt0(v_int32_8 a,v_int32_8 b,v_int32_8 c){return (v_int32_8)(a>0);}
NI static v_int32_8 v_int32_8_tst(v_int32_8 a,v_int32_8 b,v_int32_8 c){return (v_int32_8)((a&b)!=0);}
NI static v_int32_8 v_int32_8_max(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_elementwise_max(a,b);}
NI static v_int32_8 v_int32_8_min(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_elementwise_min(a,b);}
NI static v_int32_8 v_int32_8_adds(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_elementwise_add_sat(a,b);}
NI static v_int32_8 v_int32_8_subs(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_elementwise_sub_sat(a,b);}
NI static v_int32_8 v_int32_8_rbit(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_elementwise_bitreverse(a);}
NI static v_int32_8 v_int32_8_shl3(v_int32_8 a,v_int32_8 b,v_int32_8 c){return a<<3;}
NI static v_int32_8 v_int32_8_shr3(v_int32_8 a,v_int32_8 b,v_int32_8 c){return a>>3;}
NI static v_int32_8 v_int32_8_ssra(v_int32_8 a,v_int32_8 b,v_int32_8 c){return a+(b>>5);}
NI static v_int32_8 v_int32_8_sli(v_int32_8 a,v_int32_8 b,v_int32_8 c){return (a&((int32_t)7))|(b<<3);}
NI static v_int32_8 v_int32_8_shlv(v_int32_8 a,v_int32_8 b,v_int32_8 c){return a<<(b&31);}
NI static v_int32_8 v_int32_8_shrv(v_int32_8 a,v_int32_8 b,v_int32_8 c){return a>>(b&31);}
NI static v_int32_8 v_int32_8_addp1(v_int32_8 a,v_int32_8 b,v_int32_8 c){return a+((v_int32_8){}+1);}
NI static v_int32_8 v_int32_8_sum(v_int32_8 a,v_int32_8 b,v_int32_8 c){return ((v_int32_8){})+__builtin_reduce_add(a);}
NI static v_int32_8 v_int32_8_rmax(v_int32_8 a,v_int32_8 b,v_int32_8 c){return ((v_int32_8){})+__builtin_reduce_max(a);}
NI static v_int32_8 v_int32_8_rmin(v_int32_8 a,v_int32_8 b,v_int32_8 c){return ((v_int32_8){})+__builtin_reduce_min(a);}
NI static v_int32_8 v_int32_8_dup(v_int32_8 a,v_int32_8 b,v_int32_8 c){return ((v_int32_8){})+a[1];}
NI static v_int32_8 v_int32_8_ins(v_int32_8 a,v_int32_8 b,v_int32_8 c){return ({v_int32_8 r=a;r[1]=b[0];r[0]=c[1];r;});}
NI static v_int32_8 v_int32_8_insg(v_int32_8 a,v_int32_8 b,v_int32_8 c){return ({v_int32_8 r=a;r[1]=((int32_t)(a[0]*3+1));r;});}
NI static v_int32_8 v_int32_8_shr1top(v_int32_8 a,v_int32_8 b,v_int32_8 c){return a>>31;}
NI static v_int32_8 v_int32_8_hadd(v_int32_8 a,v_int32_8 b,v_int32_8 c){return (a>>1)+(b>>1);}
NI static v_int32_8 v_int32_8_abs(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_elementwise_abs(a);}
NI static v_int32_8 v_int32_8_shuf0(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_int32_8 v_int32_8_shuf1(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_int32_8 v_int32_8_shuf2(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_int32_8 v_int32_8_shuf3(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_int32_8 v_int32_8_shuf4(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_int32_8 v_int32_8_shuf5(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_int32_8 v_int32_8_shuf6(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,1,0);}
NI static v_int32_8 v_int32_8_shuf7(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,1,0);}
NI static v_int32_8 v_int32_8_shuf8(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,1,2);}
NI static v_int32_8 v_int32_8_shuf9(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,1,2);}
NI static v_int32_8 v_int32_8_shuf10(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,1,1);}
NI static v_int32_8 v_int32_8_shuf11(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,2,1);}
NI static v_int32_8 v_int32_8_shuf12(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_int32_8 v_int32_8_shuf13(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,1,2);}
NI static v_int32_8 v_int32_8_shuf14(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,1,0);}
NI static v_int32_8 v_int32_8_shuf15(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,2,3);}
NI static v_int32_8 v_int32_8_shuf16(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_shufflevector(a,b,0,3);}
typedef int32_t v_int32_16 __attribute__((vector_size(16)));
NI static v_int32_16 v_int32_16_add(v_int32_16 a,v_int32_16 b,v_int32_16 c){return a+b;}
NI static v_int32_16 v_int32_16_sub(v_int32_16 a,v_int32_16 b,v_int32_16 c){return a-b;}
NI static v_int32_16 v_int32_16_mul(v_int32_16 a,v_int32_16 b,v_int32_16 c){return a*b;}
NI static v_int32_16 v_int32_16_and(v_int32_16 a,v_int32_16 b,v_int32_16 c){return a&b;}
NI static v_int32_16 v_int32_16_bic(v_int32_16 a,v_int32_16 b,v_int32_16 c){return a&~b;}
NI static v_int32_16 v_int32_16_orn(v_int32_16 a,v_int32_16 b,v_int32_16 c){return a|~b;}
NI static v_int32_16 v_int32_16_eor(v_int32_16 a,v_int32_16 b,v_int32_16 c){return a^b;}
NI static v_int32_16 v_int32_16_bsl(v_int32_16 a,v_int32_16 b,v_int32_16 c){return (a&b)|(~a&c);}
NI static v_int32_16 v_int32_16_bit(v_int32_16 a,v_int32_16 b,v_int32_16 c){return (a&~c)|(b&c);}
NI static v_int32_16 v_int32_16_mla(v_int32_16 a,v_int32_16 b,v_int32_16 c){return a+b*c;}
NI static v_int32_16 v_int32_16_mls(v_int32_16 a,v_int32_16 b,v_int32_16 c){return a-b*c;}
NI static v_int32_16 v_int32_16_neg(v_int32_16 a,v_int32_16 b,v_int32_16 c){return -a;}
NI static v_int32_16 v_int32_16_not(v_int32_16 a,v_int32_16 b,v_int32_16 c){return ~a;}
NI static v_int32_16 v_int32_16_eq(v_int32_16 a,v_int32_16 b,v_int32_16 c){return (v_int32_16)(a==b);}
NI static v_int32_16 v_int32_16_gt(v_int32_16 a,v_int32_16 b,v_int32_16 c){return (v_int32_16)(a>b);}
NI static v_int32_16 v_int32_16_ge(v_int32_16 a,v_int32_16 b,v_int32_16 c){return (v_int32_16)(a>=b);}
NI static v_int32_16 v_int32_16_eq0(v_int32_16 a,v_int32_16 b,v_int32_16 c){return (v_int32_16)(a==0);}
NI static v_int32_16 v_int32_16_lt0(v_int32_16 a,v_int32_16 b,v_int32_16 c){return (v_int32_16)(a<0);}
NI static v_int32_16 v_int32_16_le0(v_int32_16 a,v_int32_16 b,v_int32_16 c){return (v_int32_16)(a<=0);}
NI static v_int32_16 v_int32_16_gt0(v_int32_16 a,v_int32_16 b,v_int32_16 c){return (v_int32_16)(a>0);}
NI static v_int32_16 v_int32_16_tst(v_int32_16 a,v_int32_16 b,v_int32_16 c){return (v_int32_16)((a&b)!=0);}
NI static v_int32_16 v_int32_16_max(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_elementwise_max(a,b);}
NI static v_int32_16 v_int32_16_min(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_elementwise_min(a,b);}
NI static v_int32_16 v_int32_16_adds(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_elementwise_add_sat(a,b);}
NI static v_int32_16 v_int32_16_subs(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_elementwise_sub_sat(a,b);}
NI static v_int32_16 v_int32_16_rbit(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_elementwise_bitreverse(a);}
NI static v_int32_16 v_int32_16_shl3(v_int32_16 a,v_int32_16 b,v_int32_16 c){return a<<3;}
NI static v_int32_16 v_int32_16_shr3(v_int32_16 a,v_int32_16 b,v_int32_16 c){return a>>3;}
NI static v_int32_16 v_int32_16_ssra(v_int32_16 a,v_int32_16 b,v_int32_16 c){return a+(b>>5);}
NI static v_int32_16 v_int32_16_sli(v_int32_16 a,v_int32_16 b,v_int32_16 c){return (a&((int32_t)7))|(b<<3);}
NI static v_int32_16 v_int32_16_shlv(v_int32_16 a,v_int32_16 b,v_int32_16 c){return a<<(b&31);}
NI static v_int32_16 v_int32_16_shrv(v_int32_16 a,v_int32_16 b,v_int32_16 c){return a>>(b&31);}
NI static v_int32_16 v_int32_16_addp1(v_int32_16 a,v_int32_16 b,v_int32_16 c){return a+((v_int32_16){}+1);}
NI static v_int32_16 v_int32_16_sum(v_int32_16 a,v_int32_16 b,v_int32_16 c){return ((v_int32_16){})+__builtin_reduce_add(a);}
NI static v_int32_16 v_int32_16_rmax(v_int32_16 a,v_int32_16 b,v_int32_16 c){return ((v_int32_16){})+__builtin_reduce_max(a);}
NI static v_int32_16 v_int32_16_rmin(v_int32_16 a,v_int32_16 b,v_int32_16 c){return ((v_int32_16){})+__builtin_reduce_min(a);}
NI static v_int32_16 v_int32_16_dup(v_int32_16 a,v_int32_16 b,v_int32_16 c){return ((v_int32_16){})+a[3];}
NI static v_int32_16 v_int32_16_ins(v_int32_16 a,v_int32_16 b,v_int32_16 c){return ({v_int32_16 r=a;r[2]=b[0];r[0]=c[3];r;});}
NI static v_int32_16 v_int32_16_insg(v_int32_16 a,v_int32_16 b,v_int32_16 c){return ({v_int32_16 r=a;r[3]=((int32_t)(a[0]*3+1));r;});}
NI static v_int32_16 v_int32_16_shr1top(v_int32_16 a,v_int32_16 b,v_int32_16 c){return a>>31;}
NI static v_int32_16 v_int32_16_hadd(v_int32_16 a,v_int32_16 b,v_int32_16 c){return (a>>1)+(b>>1);}
NI static v_int32_16 v_int32_16_abs(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_elementwise_abs(a);}
NI static v_int32_16 v_int32_16_shuf0(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,0,2,4,6);}
NI static v_int32_16 v_int32_16_shuf1(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,1,3,5,7);}
NI static v_int32_16 v_int32_16_shuf2(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,0,4,1,5);}
NI static v_int32_16 v_int32_16_shuf3(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,2,6,3,7);}
NI static v_int32_16 v_int32_16_shuf4(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,0,4,2,6);}
NI static v_int32_16 v_int32_16_shuf5(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,1,5,3,7);}
NI static v_int32_16 v_int32_16_shuf6(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,3,2,1,0);}
NI static v_int32_16 v_int32_16_shuf7(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,1,0,3,2);}
NI static v_int32_16 v_int32_16_shuf8(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,1,2,3,4);}
NI static v_int32_16 v_int32_16_shuf9(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,3,4,5,6);}
NI static v_int32_16 v_int32_16_shuf10(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,1,1,1,1);}
NI static v_int32_16 v_int32_16_shuf11(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,4,3,3,0);}
NI static v_int32_16 v_int32_16_shuf12(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,1,4,1,2);}
NI static v_int32_16 v_int32_16_shuf13(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,6,0,6,0);}
NI static v_int32_16 v_int32_16_shuf14(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,4,4,3,1);}
NI static v_int32_16 v_int32_16_shuf15(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,2,6,5,7);}
NI static v_int32_16 v_int32_16_shuf16(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_shufflevector(a,b,2,4,2,0);}
typedef uint32_t v_uint32_8 __attribute__((vector_size(8)));
NI static v_uint32_8 v_uint32_8_add(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return a+b;}
NI static v_uint32_8 v_uint32_8_sub(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return a-b;}
NI static v_uint32_8 v_uint32_8_mul(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return a*b;}
NI static v_uint32_8 v_uint32_8_and(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return a&b;}
NI static v_uint32_8 v_uint32_8_bic(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return a&~b;}
NI static v_uint32_8 v_uint32_8_orn(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return a|~b;}
NI static v_uint32_8 v_uint32_8_eor(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return a^b;}
NI static v_uint32_8 v_uint32_8_bsl(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return (a&b)|(~a&c);}
NI static v_uint32_8 v_uint32_8_bit(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return (a&~c)|(b&c);}
NI static v_uint32_8 v_uint32_8_mla(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return a+b*c;}
NI static v_uint32_8 v_uint32_8_mls(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return a-b*c;}
NI static v_uint32_8 v_uint32_8_neg(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return -a;}
NI static v_uint32_8 v_uint32_8_not(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return ~a;}
NI static v_uint32_8 v_uint32_8_eq(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return (v_uint32_8)(a==b);}
NI static v_uint32_8 v_uint32_8_gt(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return (v_uint32_8)(a>b);}
NI static v_uint32_8 v_uint32_8_ge(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return (v_uint32_8)(a>=b);}
NI static v_uint32_8 v_uint32_8_eq0(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return (v_uint32_8)(a==0);}
NI static v_uint32_8 v_uint32_8_lt0(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return (v_uint32_8)(a<0);}
NI static v_uint32_8 v_uint32_8_le0(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return (v_uint32_8)(a<=0);}
NI static v_uint32_8 v_uint32_8_gt0(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return (v_uint32_8)(a>0);}
NI static v_uint32_8 v_uint32_8_tst(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return (v_uint32_8)((a&b)!=0);}
NI static v_uint32_8 v_uint32_8_max(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_elementwise_max(a,b);}
NI static v_uint32_8 v_uint32_8_min(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_elementwise_min(a,b);}
NI static v_uint32_8 v_uint32_8_adds(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_elementwise_add_sat(a,b);}
NI static v_uint32_8 v_uint32_8_subs(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_elementwise_sub_sat(a,b);}
NI static v_uint32_8 v_uint32_8_rbit(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_elementwise_bitreverse(a);}
NI static v_uint32_8 v_uint32_8_shl3(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return a<<3;}
NI static v_uint32_8 v_uint32_8_shr3(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return a>>3;}
NI static v_uint32_8 v_uint32_8_ssra(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return a+(b>>5);}
NI static v_uint32_8 v_uint32_8_sli(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return (a&((uint32_t)7))|(b<<3);}
NI static v_uint32_8 v_uint32_8_shlv(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return a<<(b&31);}
NI static v_uint32_8 v_uint32_8_shrv(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return a>>(b&31);}
NI static v_uint32_8 v_uint32_8_addp1(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return a+((v_uint32_8){}+1);}
NI static v_uint32_8 v_uint32_8_sum(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return ((v_uint32_8){})+__builtin_reduce_add(a);}
NI static v_uint32_8 v_uint32_8_rmax(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return ((v_uint32_8){})+__builtin_reduce_max(a);}
NI static v_uint32_8 v_uint32_8_rmin(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return ((v_uint32_8){})+__builtin_reduce_min(a);}
NI static v_uint32_8 v_uint32_8_dup(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return ((v_uint32_8){})+a[1];}
NI static v_uint32_8 v_uint32_8_ins(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return ({v_uint32_8 r=a;r[1]=b[0];r[0]=c[1];r;});}
NI static v_uint32_8 v_uint32_8_insg(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return ({v_uint32_8 r=a;r[1]=((uint32_t)(a[0]*3+1));r;});}
NI static v_uint32_8 v_uint32_8_shr1top(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return a>>31;}
NI static v_uint32_8 v_uint32_8_hadd(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return (a>>1)+(b>>1);}
NI static v_uint32_8 v_uint32_8_shuf0(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_uint32_8 v_uint32_8_shuf1(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_uint32_8 v_uint32_8_shuf2(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_uint32_8 v_uint32_8_shuf3(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_uint32_8 v_uint32_8_shuf4(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_uint32_8 v_uint32_8_shuf5(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_uint32_8 v_uint32_8_shuf6(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,1,0);}
NI static v_uint32_8 v_uint32_8_shuf7(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,1,0);}
NI static v_uint32_8 v_uint32_8_shuf8(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,1,2);}
NI static v_uint32_8 v_uint32_8_shuf9(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,1,2);}
NI static v_uint32_8 v_uint32_8_shuf10(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,1,1);}
NI static v_uint32_8 v_uint32_8_shuf11(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,3,1);}
NI static v_uint32_8 v_uint32_8_shuf12(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,0,1);}
NI static v_uint32_8 v_uint32_8_shuf13(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,0,0);}
NI static v_uint32_8 v_uint32_8_shuf14(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,0,1);}
NI static v_uint32_8 v_uint32_8_shuf15(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,2,0);}
NI static v_uint32_8 v_uint32_8_shuf16(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_shufflevector(a,b,3,3);}
typedef uint32_t v_uint32_16 __attribute__((vector_size(16)));
NI static v_uint32_16 v_uint32_16_add(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return a+b;}
NI static v_uint32_16 v_uint32_16_sub(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return a-b;}
NI static v_uint32_16 v_uint32_16_mul(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return a*b;}
NI static v_uint32_16 v_uint32_16_and(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return a&b;}
NI static v_uint32_16 v_uint32_16_bic(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return a&~b;}
NI static v_uint32_16 v_uint32_16_orn(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return a|~b;}
NI static v_uint32_16 v_uint32_16_eor(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return a^b;}
NI static v_uint32_16 v_uint32_16_bsl(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return (a&b)|(~a&c);}
NI static v_uint32_16 v_uint32_16_bit(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return (a&~c)|(b&c);}
NI static v_uint32_16 v_uint32_16_mla(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return a+b*c;}
NI static v_uint32_16 v_uint32_16_mls(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return a-b*c;}
NI static v_uint32_16 v_uint32_16_neg(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return -a;}
NI static v_uint32_16 v_uint32_16_not(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return ~a;}
NI static v_uint32_16 v_uint32_16_eq(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return (v_uint32_16)(a==b);}
NI static v_uint32_16 v_uint32_16_gt(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return (v_uint32_16)(a>b);}
NI static v_uint32_16 v_uint32_16_ge(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return (v_uint32_16)(a>=b);}
NI static v_uint32_16 v_uint32_16_eq0(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return (v_uint32_16)(a==0);}
NI static v_uint32_16 v_uint32_16_lt0(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return (v_uint32_16)(a<0);}
NI static v_uint32_16 v_uint32_16_le0(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return (v_uint32_16)(a<=0);}
NI static v_uint32_16 v_uint32_16_gt0(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return (v_uint32_16)(a>0);}
NI static v_uint32_16 v_uint32_16_tst(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return (v_uint32_16)((a&b)!=0);}
NI static v_uint32_16 v_uint32_16_max(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_elementwise_max(a,b);}
NI static v_uint32_16 v_uint32_16_min(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_elementwise_min(a,b);}
NI static v_uint32_16 v_uint32_16_adds(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_elementwise_add_sat(a,b);}
NI static v_uint32_16 v_uint32_16_subs(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_elementwise_sub_sat(a,b);}
NI static v_uint32_16 v_uint32_16_rbit(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_elementwise_bitreverse(a);}
NI static v_uint32_16 v_uint32_16_shl3(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return a<<3;}
NI static v_uint32_16 v_uint32_16_shr3(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return a>>3;}
NI static v_uint32_16 v_uint32_16_ssra(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return a+(b>>5);}
NI static v_uint32_16 v_uint32_16_sli(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return (a&((uint32_t)7))|(b<<3);}
NI static v_uint32_16 v_uint32_16_shlv(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return a<<(b&31);}
NI static v_uint32_16 v_uint32_16_shrv(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return a>>(b&31);}
NI static v_uint32_16 v_uint32_16_addp1(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return a+((v_uint32_16){}+1);}
NI static v_uint32_16 v_uint32_16_sum(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return ((v_uint32_16){})+__builtin_reduce_add(a);}
NI static v_uint32_16 v_uint32_16_rmax(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return ((v_uint32_16){})+__builtin_reduce_max(a);}
NI static v_uint32_16 v_uint32_16_rmin(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return ((v_uint32_16){})+__builtin_reduce_min(a);}
NI static v_uint32_16 v_uint32_16_dup(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return ((v_uint32_16){})+a[3];}
NI static v_uint32_16 v_uint32_16_ins(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return ({v_uint32_16 r=a;r[2]=b[0];r[0]=c[3];r;});}
NI static v_uint32_16 v_uint32_16_insg(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return ({v_uint32_16 r=a;r[3]=((uint32_t)(a[0]*3+1));r;});}
NI static v_uint32_16 v_uint32_16_shr1top(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return a>>31;}
NI static v_uint32_16 v_uint32_16_hadd(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return (a>>1)+(b>>1);}
NI static v_uint32_16 v_uint32_16_shuf0(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,0,2,4,6);}
NI static v_uint32_16 v_uint32_16_shuf1(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,1,3,5,7);}
NI static v_uint32_16 v_uint32_16_shuf2(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,0,4,1,5);}
NI static v_uint32_16 v_uint32_16_shuf3(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,2,6,3,7);}
NI static v_uint32_16 v_uint32_16_shuf4(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,0,4,2,6);}
NI static v_uint32_16 v_uint32_16_shuf5(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,1,5,3,7);}
NI static v_uint32_16 v_uint32_16_shuf6(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,3,2,1,0);}
NI static v_uint32_16 v_uint32_16_shuf7(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,1,0,3,2);}
NI static v_uint32_16 v_uint32_16_shuf8(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,1,2,3,4);}
NI static v_uint32_16 v_uint32_16_shuf9(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,3,4,5,6);}
NI static v_uint32_16 v_uint32_16_shuf10(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,1,1,1,1);}
NI static v_uint32_16 v_uint32_16_shuf11(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,0,0,3,7);}
NI static v_uint32_16 v_uint32_16_shuf12(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,4,0,7,1);}
NI static v_uint32_16 v_uint32_16_shuf13(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,1,1,7,4);}
NI static v_uint32_16 v_uint32_16_shuf14(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,1,4,3,3);}
NI static v_uint32_16 v_uint32_16_shuf15(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,3,7,7,6);}
NI static v_uint32_16 v_uint32_16_shuf16(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_shufflevector(a,b,1,7,4,0);}
typedef int64_t v_int64_8 __attribute__((vector_size(8)));
NI static v_int64_8 v_int64_8_add(v_int64_8 a,v_int64_8 b,v_int64_8 c){return a+b;}
NI static v_int64_8 v_int64_8_sub(v_int64_8 a,v_int64_8 b,v_int64_8 c){return a-b;}
NI static v_int64_8 v_int64_8_mul(v_int64_8 a,v_int64_8 b,v_int64_8 c){return a*b;}
NI static v_int64_8 v_int64_8_and(v_int64_8 a,v_int64_8 b,v_int64_8 c){return a&b;}
NI static v_int64_8 v_int64_8_bic(v_int64_8 a,v_int64_8 b,v_int64_8 c){return a&~b;}
NI static v_int64_8 v_int64_8_orn(v_int64_8 a,v_int64_8 b,v_int64_8 c){return a|~b;}
NI static v_int64_8 v_int64_8_eor(v_int64_8 a,v_int64_8 b,v_int64_8 c){return a^b;}
NI static v_int64_8 v_int64_8_bsl(v_int64_8 a,v_int64_8 b,v_int64_8 c){return (a&b)|(~a&c);}
NI static v_int64_8 v_int64_8_bit(v_int64_8 a,v_int64_8 b,v_int64_8 c){return (a&~c)|(b&c);}
NI static v_int64_8 v_int64_8_mla(v_int64_8 a,v_int64_8 b,v_int64_8 c){return a+b*c;}
NI static v_int64_8 v_int64_8_mls(v_int64_8 a,v_int64_8 b,v_int64_8 c){return a-b*c;}
NI static v_int64_8 v_int64_8_neg(v_int64_8 a,v_int64_8 b,v_int64_8 c){return -a;}
NI static v_int64_8 v_int64_8_not(v_int64_8 a,v_int64_8 b,v_int64_8 c){return ~a;}
NI static v_int64_8 v_int64_8_eq(v_int64_8 a,v_int64_8 b,v_int64_8 c){return (v_int64_8)(a==b);}
NI static v_int64_8 v_int64_8_gt(v_int64_8 a,v_int64_8 b,v_int64_8 c){return (v_int64_8)(a>b);}
NI static v_int64_8 v_int64_8_ge(v_int64_8 a,v_int64_8 b,v_int64_8 c){return (v_int64_8)(a>=b);}
NI static v_int64_8 v_int64_8_eq0(v_int64_8 a,v_int64_8 b,v_int64_8 c){return (v_int64_8)(a==0);}
NI static v_int64_8 v_int64_8_lt0(v_int64_8 a,v_int64_8 b,v_int64_8 c){return (v_int64_8)(a<0);}
NI static v_int64_8 v_int64_8_le0(v_int64_8 a,v_int64_8 b,v_int64_8 c){return (v_int64_8)(a<=0);}
NI static v_int64_8 v_int64_8_gt0(v_int64_8 a,v_int64_8 b,v_int64_8 c){return (v_int64_8)(a>0);}
NI static v_int64_8 v_int64_8_tst(v_int64_8 a,v_int64_8 b,v_int64_8 c){return (v_int64_8)((a&b)!=0);}
NI static v_int64_8 v_int64_8_max(v_int64_8 a,v_int64_8 b,v_int64_8 c){return __builtin_elementwise_max(a,b);}
NI static v_int64_8 v_int64_8_min(v_int64_8 a,v_int64_8 b,v_int64_8 c){return __builtin_elementwise_min(a,b);}
NI static v_int64_8 v_int64_8_adds(v_int64_8 a,v_int64_8 b,v_int64_8 c){return __builtin_elementwise_add_sat(a,b);}
NI static v_int64_8 v_int64_8_subs(v_int64_8 a,v_int64_8 b,v_int64_8 c){return __builtin_elementwise_sub_sat(a,b);}
NI static v_int64_8 v_int64_8_rbit(v_int64_8 a,v_int64_8 b,v_int64_8 c){return __builtin_elementwise_bitreverse(a);}
NI static v_int64_8 v_int64_8_shl3(v_int64_8 a,v_int64_8 b,v_int64_8 c){return a<<3;}
NI static v_int64_8 v_int64_8_shr3(v_int64_8 a,v_int64_8 b,v_int64_8 c){return a>>3;}
NI static v_int64_8 v_int64_8_ssra(v_int64_8 a,v_int64_8 b,v_int64_8 c){return a+(b>>5);}
NI static v_int64_8 v_int64_8_sli(v_int64_8 a,v_int64_8 b,v_int64_8 c){return (a&((int64_t)7))|(b<<3);}
NI static v_int64_8 v_int64_8_shlv(v_int64_8 a,v_int64_8 b,v_int64_8 c){return a<<(b&63);}
NI static v_int64_8 v_int64_8_shrv(v_int64_8 a,v_int64_8 b,v_int64_8 c){return a>>(b&63);}
NI static v_int64_8 v_int64_8_addp1(v_int64_8 a,v_int64_8 b,v_int64_8 c){return a+((v_int64_8){}+1);}
NI static v_int64_8 v_int64_8_sum(v_int64_8 a,v_int64_8 b,v_int64_8 c){return ((v_int64_8){})+__builtin_reduce_add(a);}
NI static v_int64_8 v_int64_8_rmax(v_int64_8 a,v_int64_8 b,v_int64_8 c){return ((v_int64_8){})+__builtin_reduce_max(a);}
NI static v_int64_8 v_int64_8_rmin(v_int64_8 a,v_int64_8 b,v_int64_8 c){return ((v_int64_8){})+__builtin_reduce_min(a);}
NI static v_int64_8 v_int64_8_dup(v_int64_8 a,v_int64_8 b,v_int64_8 c){return ((v_int64_8){})+a[0];}
NI static v_int64_8 v_int64_8_ins(v_int64_8 a,v_int64_8 b,v_int64_8 c){return ({v_int64_8 r=a;r[0]=b[0];r[0]=c[0];r;});}
NI static v_int64_8 v_int64_8_insg(v_int64_8 a,v_int64_8 b,v_int64_8 c){return ({v_int64_8 r=a;r[0]=((int64_t)(a[0]*3+1));r;});}
NI static v_int64_8 v_int64_8_shr1top(v_int64_8 a,v_int64_8 b,v_int64_8 c){return a>>63;}
NI static v_int64_8 v_int64_8_hadd(v_int64_8 a,v_int64_8 b,v_int64_8 c){return (a>>1)+(b>>1);}
NI static v_int64_8 v_int64_8_abs(v_int64_8 a,v_int64_8 b,v_int64_8 c){return __builtin_elementwise_abs(a);}
typedef int64_t v_int64_16 __attribute__((vector_size(16)));
NI static v_int64_16 v_int64_16_add(v_int64_16 a,v_int64_16 b,v_int64_16 c){return a+b;}
NI static v_int64_16 v_int64_16_sub(v_int64_16 a,v_int64_16 b,v_int64_16 c){return a-b;}
NI static v_int64_16 v_int64_16_mul(v_int64_16 a,v_int64_16 b,v_int64_16 c){return a*b;}
NI static v_int64_16 v_int64_16_and(v_int64_16 a,v_int64_16 b,v_int64_16 c){return a&b;}
NI static v_int64_16 v_int64_16_bic(v_int64_16 a,v_int64_16 b,v_int64_16 c){return a&~b;}
NI static v_int64_16 v_int64_16_orn(v_int64_16 a,v_int64_16 b,v_int64_16 c){return a|~b;}
NI static v_int64_16 v_int64_16_eor(v_int64_16 a,v_int64_16 b,v_int64_16 c){return a^b;}
NI static v_int64_16 v_int64_16_bsl(v_int64_16 a,v_int64_16 b,v_int64_16 c){return (a&b)|(~a&c);}
NI static v_int64_16 v_int64_16_bit(v_int64_16 a,v_int64_16 b,v_int64_16 c){return (a&~c)|(b&c);}
NI static v_int64_16 v_int64_16_mla(v_int64_16 a,v_int64_16 b,v_int64_16 c){return a+b*c;}
NI static v_int64_16 v_int64_16_mls(v_int64_16 a,v_int64_16 b,v_int64_16 c){return a-b*c;}
NI static v_int64_16 v_int64_16_neg(v_int64_16 a,v_int64_16 b,v_int64_16 c){return -a;}
NI static v_int64_16 v_int64_16_not(v_int64_16 a,v_int64_16 b,v_int64_16 c){return ~a;}
NI static v_int64_16 v_int64_16_eq(v_int64_16 a,v_int64_16 b,v_int64_16 c){return (v_int64_16)(a==b);}
NI static v_int64_16 v_int64_16_gt(v_int64_16 a,v_int64_16 b,v_int64_16 c){return (v_int64_16)(a>b);}
NI static v_int64_16 v_int64_16_ge(v_int64_16 a,v_int64_16 b,v_int64_16 c){return (v_int64_16)(a>=b);}
NI static v_int64_16 v_int64_16_eq0(v_int64_16 a,v_int64_16 b,v_int64_16 c){return (v_int64_16)(a==0);}
NI static v_int64_16 v_int64_16_lt0(v_int64_16 a,v_int64_16 b,v_int64_16 c){return (v_int64_16)(a<0);}
NI static v_int64_16 v_int64_16_le0(v_int64_16 a,v_int64_16 b,v_int64_16 c){return (v_int64_16)(a<=0);}
NI static v_int64_16 v_int64_16_gt0(v_int64_16 a,v_int64_16 b,v_int64_16 c){return (v_int64_16)(a>0);}
NI static v_int64_16 v_int64_16_tst(v_int64_16 a,v_int64_16 b,v_int64_16 c){return (v_int64_16)((a&b)!=0);}
NI static v_int64_16 v_int64_16_max(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_elementwise_max(a,b);}
NI static v_int64_16 v_int64_16_min(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_elementwise_min(a,b);}
NI static v_int64_16 v_int64_16_adds(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_elementwise_add_sat(a,b);}
NI static v_int64_16 v_int64_16_subs(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_elementwise_sub_sat(a,b);}
NI static v_int64_16 v_int64_16_rbit(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_elementwise_bitreverse(a);}
NI static v_int64_16 v_int64_16_shl3(v_int64_16 a,v_int64_16 b,v_int64_16 c){return a<<3;}
NI static v_int64_16 v_int64_16_shr3(v_int64_16 a,v_int64_16 b,v_int64_16 c){return a>>3;}
NI static v_int64_16 v_int64_16_ssra(v_int64_16 a,v_int64_16 b,v_int64_16 c){return a+(b>>5);}
NI static v_int64_16 v_int64_16_sli(v_int64_16 a,v_int64_16 b,v_int64_16 c){return (a&((int64_t)7))|(b<<3);}
NI static v_int64_16 v_int64_16_shlv(v_int64_16 a,v_int64_16 b,v_int64_16 c){return a<<(b&63);}
NI static v_int64_16 v_int64_16_shrv(v_int64_16 a,v_int64_16 b,v_int64_16 c){return a>>(b&63);}
NI static v_int64_16 v_int64_16_addp1(v_int64_16 a,v_int64_16 b,v_int64_16 c){return a+((v_int64_16){}+1);}
NI static v_int64_16 v_int64_16_sum(v_int64_16 a,v_int64_16 b,v_int64_16 c){return ((v_int64_16){})+__builtin_reduce_add(a);}
NI static v_int64_16 v_int64_16_rmax(v_int64_16 a,v_int64_16 b,v_int64_16 c){return ((v_int64_16){})+__builtin_reduce_max(a);}
NI static v_int64_16 v_int64_16_rmin(v_int64_16 a,v_int64_16 b,v_int64_16 c){return ((v_int64_16){})+__builtin_reduce_min(a);}
NI static v_int64_16 v_int64_16_dup(v_int64_16 a,v_int64_16 b,v_int64_16 c){return ((v_int64_16){})+a[1];}
NI static v_int64_16 v_int64_16_ins(v_int64_16 a,v_int64_16 b,v_int64_16 c){return ({v_int64_16 r=a;r[1]=b[0];r[0]=c[1];r;});}
NI static v_int64_16 v_int64_16_insg(v_int64_16 a,v_int64_16 b,v_int64_16 c){return ({v_int64_16 r=a;r[1]=((int64_t)(a[0]*3+1));r;});}
NI static v_int64_16 v_int64_16_shr1top(v_int64_16 a,v_int64_16 b,v_int64_16 c){return a>>63;}
NI static v_int64_16 v_int64_16_hadd(v_int64_16 a,v_int64_16 b,v_int64_16 c){return (a>>1)+(b>>1);}
NI static v_int64_16 v_int64_16_abs(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_elementwise_abs(a);}
NI static v_int64_16 v_int64_16_shuf0(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_int64_16 v_int64_16_shuf1(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_int64_16 v_int64_16_shuf2(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_int64_16 v_int64_16_shuf3(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_int64_16 v_int64_16_shuf4(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_int64_16 v_int64_16_shuf5(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_int64_16 v_int64_16_shuf6(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,1,0);}
NI static v_int64_16 v_int64_16_shuf7(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,1,0);}
NI static v_int64_16 v_int64_16_shuf8(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,1,2);}
NI static v_int64_16 v_int64_16_shuf9(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,1,2);}
NI static v_int64_16 v_int64_16_shuf10(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,1,1);}
NI static v_int64_16 v_int64_16_shuf11(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,1,0);}
NI static v_int64_16 v_int64_16_shuf12(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,1,2);}
NI static v_int64_16 v_int64_16_shuf13(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,2,2);}
NI static v_int64_16 v_int64_16_shuf14(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,1,0);}
NI static v_int64_16 v_int64_16_shuf15(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,3,0);}
NI static v_int64_16 v_int64_16_shuf16(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_shufflevector(a,b,3,2);}
typedef uint64_t v_uint64_8 __attribute__((vector_size(8)));
NI static v_uint64_8 v_uint64_8_add(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return a+b;}
NI static v_uint64_8 v_uint64_8_sub(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return a-b;}
NI static v_uint64_8 v_uint64_8_mul(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return a*b;}
NI static v_uint64_8 v_uint64_8_and(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return a&b;}
NI static v_uint64_8 v_uint64_8_bic(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return a&~b;}
NI static v_uint64_8 v_uint64_8_orn(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return a|~b;}
NI static v_uint64_8 v_uint64_8_eor(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return a^b;}
NI static v_uint64_8 v_uint64_8_bsl(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return (a&b)|(~a&c);}
NI static v_uint64_8 v_uint64_8_bit(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return (a&~c)|(b&c);}
NI static v_uint64_8 v_uint64_8_mla(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return a+b*c;}
NI static v_uint64_8 v_uint64_8_mls(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return a-b*c;}
NI static v_uint64_8 v_uint64_8_neg(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return -a;}
NI static v_uint64_8 v_uint64_8_not(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return ~a;}
NI static v_uint64_8 v_uint64_8_eq(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return (v_uint64_8)(a==b);}
NI static v_uint64_8 v_uint64_8_gt(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return (v_uint64_8)(a>b);}
NI static v_uint64_8 v_uint64_8_ge(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return (v_uint64_8)(a>=b);}
NI static v_uint64_8 v_uint64_8_eq0(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return (v_uint64_8)(a==0);}
NI static v_uint64_8 v_uint64_8_lt0(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return (v_uint64_8)(a<0);}
NI static v_uint64_8 v_uint64_8_le0(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return (v_uint64_8)(a<=0);}
NI static v_uint64_8 v_uint64_8_gt0(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return (v_uint64_8)(a>0);}
NI static v_uint64_8 v_uint64_8_tst(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return (v_uint64_8)((a&b)!=0);}
NI static v_uint64_8 v_uint64_8_max(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return __builtin_elementwise_max(a,b);}
NI static v_uint64_8 v_uint64_8_min(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return __builtin_elementwise_min(a,b);}
NI static v_uint64_8 v_uint64_8_adds(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return __builtin_elementwise_add_sat(a,b);}
NI static v_uint64_8 v_uint64_8_subs(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return __builtin_elementwise_sub_sat(a,b);}
NI static v_uint64_8 v_uint64_8_rbit(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return __builtin_elementwise_bitreverse(a);}
NI static v_uint64_8 v_uint64_8_shl3(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return a<<3;}
NI static v_uint64_8 v_uint64_8_shr3(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return a>>3;}
NI static v_uint64_8 v_uint64_8_ssra(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return a+(b>>5);}
NI static v_uint64_8 v_uint64_8_sli(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return (a&((uint64_t)7))|(b<<3);}
NI static v_uint64_8 v_uint64_8_shlv(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return a<<(b&63);}
NI static v_uint64_8 v_uint64_8_shrv(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return a>>(b&63);}
NI static v_uint64_8 v_uint64_8_addp1(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return a+((v_uint64_8){}+1);}
NI static v_uint64_8 v_uint64_8_sum(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return ((v_uint64_8){})+__builtin_reduce_add(a);}
NI static v_uint64_8 v_uint64_8_rmax(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return ((v_uint64_8){})+__builtin_reduce_max(a);}
NI static v_uint64_8 v_uint64_8_rmin(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return ((v_uint64_8){})+__builtin_reduce_min(a);}
NI static v_uint64_8 v_uint64_8_dup(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return ((v_uint64_8){})+a[0];}
NI static v_uint64_8 v_uint64_8_ins(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return ({v_uint64_8 r=a;r[0]=b[0];r[0]=c[0];r;});}
NI static v_uint64_8 v_uint64_8_insg(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return ({v_uint64_8 r=a;r[0]=((uint64_t)(a[0]*3+1));r;});}
NI static v_uint64_8 v_uint64_8_shr1top(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return a>>63;}
NI static v_uint64_8 v_uint64_8_hadd(v_uint64_8 a,v_uint64_8 b,v_uint64_8 c){return (a>>1)+(b>>1);}
typedef uint64_t v_uint64_16 __attribute__((vector_size(16)));
NI static v_uint64_16 v_uint64_16_add(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return a+b;}
NI static v_uint64_16 v_uint64_16_sub(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return a-b;}
NI static v_uint64_16 v_uint64_16_mul(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return a*b;}
NI static v_uint64_16 v_uint64_16_and(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return a&b;}
NI static v_uint64_16 v_uint64_16_bic(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return a&~b;}
NI static v_uint64_16 v_uint64_16_orn(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return a|~b;}
NI static v_uint64_16 v_uint64_16_eor(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return a^b;}
NI static v_uint64_16 v_uint64_16_bsl(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return (a&b)|(~a&c);}
NI static v_uint64_16 v_uint64_16_bit(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return (a&~c)|(b&c);}
NI static v_uint64_16 v_uint64_16_mla(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return a+b*c;}
NI static v_uint64_16 v_uint64_16_mls(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return a-b*c;}
NI static v_uint64_16 v_uint64_16_neg(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return -a;}
NI static v_uint64_16 v_uint64_16_not(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return ~a;}
NI static v_uint64_16 v_uint64_16_eq(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return (v_uint64_16)(a==b);}
NI static v_uint64_16 v_uint64_16_gt(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return (v_uint64_16)(a>b);}
NI static v_uint64_16 v_uint64_16_ge(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return (v_uint64_16)(a>=b);}
NI static v_uint64_16 v_uint64_16_eq0(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return (v_uint64_16)(a==0);}
NI static v_uint64_16 v_uint64_16_lt0(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return (v_uint64_16)(a<0);}
NI static v_uint64_16 v_uint64_16_le0(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return (v_uint64_16)(a<=0);}
NI static v_uint64_16 v_uint64_16_gt0(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return (v_uint64_16)(a>0);}
NI static v_uint64_16 v_uint64_16_tst(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return (v_uint64_16)((a&b)!=0);}
NI static v_uint64_16 v_uint64_16_max(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_elementwise_max(a,b);}
NI static v_uint64_16 v_uint64_16_min(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_elementwise_min(a,b);}
NI static v_uint64_16 v_uint64_16_adds(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_elementwise_add_sat(a,b);}
NI static v_uint64_16 v_uint64_16_subs(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_elementwise_sub_sat(a,b);}
NI static v_uint64_16 v_uint64_16_rbit(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_elementwise_bitreverse(a);}
NI static v_uint64_16 v_uint64_16_shl3(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return a<<3;}
NI static v_uint64_16 v_uint64_16_shr3(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return a>>3;}
NI static v_uint64_16 v_uint64_16_ssra(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return a+(b>>5);}
NI static v_uint64_16 v_uint64_16_sli(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return (a&((uint64_t)7))|(b<<3);}
NI static v_uint64_16 v_uint64_16_shlv(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return a<<(b&63);}
NI static v_uint64_16 v_uint64_16_shrv(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return a>>(b&63);}
NI static v_uint64_16 v_uint64_16_addp1(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return a+((v_uint64_16){}+1);}
NI static v_uint64_16 v_uint64_16_sum(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return ((v_uint64_16){})+__builtin_reduce_add(a);}
NI static v_uint64_16 v_uint64_16_rmax(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return ((v_uint64_16){})+__builtin_reduce_max(a);}
NI static v_uint64_16 v_uint64_16_rmin(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return ((v_uint64_16){})+__builtin_reduce_min(a);}
NI static v_uint64_16 v_uint64_16_dup(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return ((v_uint64_16){})+a[1];}
NI static v_uint64_16 v_uint64_16_ins(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return ({v_uint64_16 r=a;r[1]=b[0];r[0]=c[1];r;});}
NI static v_uint64_16 v_uint64_16_insg(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return ({v_uint64_16 r=a;r[1]=((uint64_t)(a[0]*3+1));r;});}
NI static v_uint64_16 v_uint64_16_shr1top(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return a>>63;}
NI static v_uint64_16 v_uint64_16_hadd(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return (a>>1)+(b>>1);}
NI static v_uint64_16 v_uint64_16_shuf0(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_uint64_16 v_uint64_16_shuf1(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_uint64_16 v_uint64_16_shuf2(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_uint64_16 v_uint64_16_shuf3(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_uint64_16 v_uint64_16_shuf4(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_uint64_16 v_uint64_16_shuf5(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_uint64_16 v_uint64_16_shuf6(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,1,0);}
NI static v_uint64_16 v_uint64_16_shuf7(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,1,0);}
NI static v_uint64_16 v_uint64_16_shuf8(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,1,2);}
NI static v_uint64_16 v_uint64_16_shuf9(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,1,2);}
NI static v_uint64_16 v_uint64_16_shuf10(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,1,1);}
NI static v_uint64_16 v_uint64_16_shuf11(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,0,1);}
NI static v_uint64_16 v_uint64_16_shuf12(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,3,2);}
NI static v_uint64_16 v_uint64_16_shuf13(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,2,3);}
NI static v_uint64_16 v_uint64_16_shuf14(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,3,3);}
NI static v_uint64_16 v_uint64_16_shuf15(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,0,1);}
NI static v_uint64_16 v_uint64_16_shuf16(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_shufflevector(a,b,2,0);}
typedef float v_float_8 __attribute__((vector_size(8)));
NI static v_float_8 v_float_8_fadd(v_float_8 a,v_float_8 b,v_float_8 c){return a+b;}
NI static v_float_8 v_float_8_fsub(v_float_8 a,v_float_8 b,v_float_8 c){return a-b;}
NI static v_float_8 v_float_8_fmul(v_float_8 a,v_float_8 b,v_float_8 c){return a*b;}
NI static v_float_8 v_float_8_feq(v_float_8 a,v_float_8 b,v_float_8 c){return (v_float_8)((v_int32_8)(a==b)&(v_int32_8)b);}
NI static v_float_8 v_float_8_fgt(v_float_8 a,v_float_8 b,v_float_8 c){return (v_float_8)((v_int32_8)(a>b)&(v_int32_8)b);}
NI static v_float_8 v_float_8_fge(v_float_8 a,v_float_8 b,v_float_8 c){return (v_float_8)((v_int32_8)(a>=b)|1);}
NI static v_float_8 v_float_8_flt0(v_float_8 a,v_float_8 b,v_float_8 c){return (v_float_8)((v_int32_8)(a<0)|1);}
NI static v_float_8 v_float_8_fmla(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_elementwise_fma(b,c,a);}
NI static v_float_8 v_float_8_fabs(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_elementwise_abs(a);}
NI static v_float_8 v_float_8_floor(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_elementwise_floor(a);}
NI static v_float_8 v_float_8_ceil(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_elementwise_ceil(a);}
NI static v_float_8 v_float_8_trunc(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_elementwise_trunc(a);}
NI static v_float_8 v_float_8_reven(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_elementwise_roundeven(a);}
NI static v_float_8 v_float_8_cvtsi(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_convertvector((v_int32_8)a,v_float_8);}
NI static v_float_8 v_float_8_cvtui(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_convertvector((v_uint32_8)a,v_float_8);}
NI static v_float_8 v_float_8_shuf0(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_float_8 v_float_8_shuf1(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_float_8 v_float_8_shuf2(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_float_8 v_float_8_shuf3(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_float_8 v_float_8_shuf4(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_float_8 v_float_8_shuf5(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_float_8 v_float_8_shuf6(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,1,0);}
NI static v_float_8 v_float_8_shuf7(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,1,0);}
NI static v_float_8 v_float_8_shuf8(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,1,2);}
NI static v_float_8 v_float_8_shuf9(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,1,2);}
NI static v_float_8 v_float_8_shuf10(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,1,1);}
NI static v_float_8 v_float_8_shuf11(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,3,0);}
NI static v_float_8 v_float_8_shuf12(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,2,3);}
NI static v_float_8 v_float_8_shuf13(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,0,3);}
NI static v_float_8 v_float_8_shuf14(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,2,3);}
NI static v_float_8 v_float_8_shuf15(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,1,1);}
NI static v_float_8 v_float_8_shuf16(v_float_8 a,v_float_8 b,v_float_8 c){return __builtin_shufflevector(a,b,0,0);}
typedef float v_float_16 __attribute__((vector_size(16)));
NI static v_float_16 v_float_16_fadd(v_float_16 a,v_float_16 b,v_float_16 c){return a+b;}
NI static v_float_16 v_float_16_fsub(v_float_16 a,v_float_16 b,v_float_16 c){return a-b;}
NI static v_float_16 v_float_16_fmul(v_float_16 a,v_float_16 b,v_float_16 c){return a*b;}
NI static v_float_16 v_float_16_feq(v_float_16 a,v_float_16 b,v_float_16 c){return (v_float_16)((v_int32_16)(a==b)&(v_int32_16)b);}
NI static v_float_16 v_float_16_fgt(v_float_16 a,v_float_16 b,v_float_16 c){return (v_float_16)((v_int32_16)(a>b)&(v_int32_16)b);}
NI static v_float_16 v_float_16_fge(v_float_16 a,v_float_16 b,v_float_16 c){return (v_float_16)((v_int32_16)(a>=b)|1);}
NI static v_float_16 v_float_16_flt0(v_float_16 a,v_float_16 b,v_float_16 c){return (v_float_16)((v_int32_16)(a<0)|1);}
NI static v_float_16 v_float_16_fmla(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_elementwise_fma(b,c,a);}
NI static v_float_16 v_float_16_fabs(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_elementwise_abs(a);}
NI static v_float_16 v_float_16_floor(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_elementwise_floor(a);}
NI static v_float_16 v_float_16_ceil(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_elementwise_ceil(a);}
NI static v_float_16 v_float_16_trunc(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_elementwise_trunc(a);}
NI static v_float_16 v_float_16_reven(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_elementwise_roundeven(a);}
NI static v_float_16 v_float_16_cvtsi(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_convertvector((v_int32_16)a,v_float_16);}
NI static v_float_16 v_float_16_cvtui(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_convertvector((v_uint32_16)a,v_float_16);}
NI static v_float_16 v_float_16_shuf0(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,0,2,4,6);}
NI static v_float_16 v_float_16_shuf1(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,1,3,5,7);}
NI static v_float_16 v_float_16_shuf2(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,0,4,1,5);}
NI static v_float_16 v_float_16_shuf3(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,2,6,3,7);}
NI static v_float_16 v_float_16_shuf4(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,0,4,2,6);}
NI static v_float_16 v_float_16_shuf5(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,1,5,3,7);}
NI static v_float_16 v_float_16_shuf6(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,3,2,1,0);}
NI static v_float_16 v_float_16_shuf7(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,1,0,3,2);}
NI static v_float_16 v_float_16_shuf8(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,1,2,3,4);}
NI static v_float_16 v_float_16_shuf9(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,3,4,5,6);}
NI static v_float_16 v_float_16_shuf10(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,1,1,1,1);}
NI static v_float_16 v_float_16_shuf11(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,2,4,5,2);}
NI static v_float_16 v_float_16_shuf12(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,4,1,5,3);}
NI static v_float_16 v_float_16_shuf13(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,7,7,6,0);}
NI static v_float_16 v_float_16_shuf14(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,2,0,7,7);}
NI static v_float_16 v_float_16_shuf15(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,6,4,2,6);}
NI static v_float_16 v_float_16_shuf16(v_float_16 a,v_float_16 b,v_float_16 c){return __builtin_shufflevector(a,b,5,6,5,1);}
typedef double v_double_8 __attribute__((vector_size(8)));
NI static v_double_8 v_double_8_fadd(v_double_8 a,v_double_8 b,v_double_8 c){return a+b;}
NI static v_double_8 v_double_8_fsub(v_double_8 a,v_double_8 b,v_double_8 c){return a-b;}
NI static v_double_8 v_double_8_fmul(v_double_8 a,v_double_8 b,v_double_8 c){return a*b;}
NI static v_double_8 v_double_8_feq(v_double_8 a,v_double_8 b,v_double_8 c){return (v_double_8)((v_int64_8)(a==b)&(v_int64_8)b);}
NI static v_double_8 v_double_8_fgt(v_double_8 a,v_double_8 b,v_double_8 c){return (v_double_8)((v_int64_8)(a>b)&(v_int64_8)b);}
NI static v_double_8 v_double_8_fge(v_double_8 a,v_double_8 b,v_double_8 c){return (v_double_8)((v_int64_8)(a>=b)|1);}
NI static v_double_8 v_double_8_flt0(v_double_8 a,v_double_8 b,v_double_8 c){return (v_double_8)((v_int64_8)(a<0)|1);}
NI static v_double_8 v_double_8_fmla(v_double_8 a,v_double_8 b,v_double_8 c){return __builtin_elementwise_fma(b,c,a);}
NI static v_double_8 v_double_8_fabs(v_double_8 a,v_double_8 b,v_double_8 c){return __builtin_elementwise_abs(a);}
NI static v_double_8 v_double_8_floor(v_double_8 a,v_double_8 b,v_double_8 c){return __builtin_elementwise_floor(a);}
NI static v_double_8 v_double_8_ceil(v_double_8 a,v_double_8 b,v_double_8 c){return __builtin_elementwise_ceil(a);}
NI static v_double_8 v_double_8_trunc(v_double_8 a,v_double_8 b,v_double_8 c){return __builtin_elementwise_trunc(a);}
NI static v_double_8 v_double_8_reven(v_double_8 a,v_double_8 b,v_double_8 c){return __builtin_elementwise_roundeven(a);}
NI static v_double_8 v_double_8_cvtsi(v_double_8 a,v_double_8 b,v_double_8 c){return __builtin_convertvector((v_int64_8)a,v_double_8);}
NI static v_double_8 v_double_8_cvtui(v_double_8 a,v_double_8 b,v_double_8 c){return __builtin_convertvector((v_uint64_8)a,v_double_8);}
typedef double v_double_16 __attribute__((vector_size(16)));
NI static v_double_16 v_double_16_fadd(v_double_16 a,v_double_16 b,v_double_16 c){return a+b;}
NI static v_double_16 v_double_16_fsub(v_double_16 a,v_double_16 b,v_double_16 c){return a-b;}
NI static v_double_16 v_double_16_fmul(v_double_16 a,v_double_16 b,v_double_16 c){return a*b;}
NI static v_double_16 v_double_16_feq(v_double_16 a,v_double_16 b,v_double_16 c){return (v_double_16)((v_int64_16)(a==b)&(v_int64_16)b);}
NI static v_double_16 v_double_16_fgt(v_double_16 a,v_double_16 b,v_double_16 c){return (v_double_16)((v_int64_16)(a>b)&(v_int64_16)b);}
NI static v_double_16 v_double_16_fge(v_double_16 a,v_double_16 b,v_double_16 c){return (v_double_16)((v_int64_16)(a>=b)|1);}
NI static v_double_16 v_double_16_flt0(v_double_16 a,v_double_16 b,v_double_16 c){return (v_double_16)((v_int64_16)(a<0)|1);}
NI static v_double_16 v_double_16_fmla(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_elementwise_fma(b,c,a);}
NI static v_double_16 v_double_16_fabs(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_elementwise_abs(a);}
NI static v_double_16 v_double_16_floor(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_elementwise_floor(a);}
NI static v_double_16 v_double_16_ceil(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_elementwise_ceil(a);}
NI static v_double_16 v_double_16_trunc(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_elementwise_trunc(a);}
NI static v_double_16 v_double_16_reven(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_elementwise_roundeven(a);}
NI static v_double_16 v_double_16_cvtsi(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_convertvector((v_int64_16)a,v_double_16);}
NI static v_double_16 v_double_16_cvtui(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_convertvector((v_uint64_16)a,v_double_16);}
NI static v_double_16 v_double_16_shuf0(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_double_16 v_double_16_shuf1(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_double_16 v_double_16_shuf2(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_double_16 v_double_16_shuf3(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_double_16 v_double_16_shuf4(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,0,2);}
NI static v_double_16 v_double_16_shuf5(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,1,3);}
NI static v_double_16 v_double_16_shuf6(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,1,0);}
NI static v_double_16 v_double_16_shuf7(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,1,0);}
NI static v_double_16 v_double_16_shuf8(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,1,2);}
NI static v_double_16 v_double_16_shuf9(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,1,2);}
NI static v_double_16 v_double_16_shuf10(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,1,1);}
NI static v_double_16 v_double_16_shuf11(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,2,0);}
NI static v_double_16 v_double_16_shuf12(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,2,2);}
NI static v_double_16 v_double_16_shuf13(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,3,0);}
NI static v_double_16 v_double_16_shuf14(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,1,0);}
NI static v_double_16 v_double_16_shuf15(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,2,2);}
NI static v_double_16 v_double_16_shuf16(v_double_16 a,v_double_16 b,v_double_16 c){return __builtin_shufflevector(a,b,2,0);}
NI static v_int16_16 v_int8_8_xtl(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_convertvector(a,v_int16_16);}
NI static v_int16_16 v_int8_8_mull(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_convertvector(a,v_int16_16)*__builtin_convertvector(b,v_int16_16);}
NI static v_int16_16 v_int8_8_addl(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_convertvector(a,v_int16_16)+__builtin_convertvector(b,v_int16_16);}
NI static v_int16_16 v_int8_8_subl(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_convertvector(a,v_int16_16)-__builtin_convertvector(b,v_int16_16);}
NI static v_int16_16 v_int8_8_shll(v_int8_8 a,v_int8_8 b,v_int8_8 c){return __builtin_convertvector(a,v_int16_16)<<3;}
NI static v_int16_16 v_int8_16_xtl2(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,8,9,10,11,12,13,14,15),v_int16_16);}
NI static v_int16_16 v_int8_16_mull2(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,8,9,10,11,12,13,14,15),v_int16_16)*__builtin_convertvector(__builtin_shufflevector(b,b,8,9,10,11,12,13,14,15),v_int16_16);}
NI static v_int16_16 v_int8_16_addl2(v_int8_16 a,v_int8_16 b,v_int8_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,8,9,10,11,12,13,14,15),v_int16_16)+__builtin_convertvector(__builtin_shufflevector(b,b,8,9,10,11,12,13,14,15),v_int16_16);}
NI static v_int8_8 v_int16_16_xtn(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_convertvector(a,v_int8_8);}
NI static v_int8_8 v_int16_16_shrn(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_convertvector(a>>4,v_int8_8);}
NI static v_int8_8 v_int16_16_addhn(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_convertvector((a+b)>>8,v_int8_8);}
NI static v_int8_8 v_int16_16_rshrn(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_convertvector((a+8)>>4,v_int8_8);}
NI static v_int8_8 v_int16_16_qxtn(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_convertvector(__builtin_elementwise_max(__builtin_elementwise_min(a,(v_int16_16){}+127),(v_int16_16){}+(-128)),v_int8_8);}
NI static v_uint16_16 v_uint8_8_xtl(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_convertvector(a,v_uint16_16);}
NI static v_uint16_16 v_uint8_8_mull(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_convertvector(a,v_uint16_16)*__builtin_convertvector(b,v_uint16_16);}
NI static v_uint16_16 v_uint8_8_addl(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_convertvector(a,v_uint16_16)+__builtin_convertvector(b,v_uint16_16);}
NI static v_uint16_16 v_uint8_8_subl(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_convertvector(a,v_uint16_16)-__builtin_convertvector(b,v_uint16_16);}
NI static v_uint16_16 v_uint8_8_shll(v_uint8_8 a,v_uint8_8 b,v_uint8_8 c){return __builtin_convertvector(a,v_uint16_16)<<3;}
NI static v_uint16_16 v_uint8_16_xtl2(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,8,9,10,11,12,13,14,15),v_uint16_16);}
NI static v_uint16_16 v_uint8_16_mull2(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,8,9,10,11,12,13,14,15),v_uint16_16)*__builtin_convertvector(__builtin_shufflevector(b,b,8,9,10,11,12,13,14,15),v_uint16_16);}
NI static v_uint16_16 v_uint8_16_addl2(v_uint8_16 a,v_uint8_16 b,v_uint8_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,8,9,10,11,12,13,14,15),v_uint16_16)+__builtin_convertvector(__builtin_shufflevector(b,b,8,9,10,11,12,13,14,15),v_uint16_16);}
NI static v_uint8_8 v_uint16_16_xtn(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_convertvector(a,v_uint8_8);}
NI static v_uint8_8 v_uint16_16_shrn(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_convertvector(a>>4,v_uint8_8);}
NI static v_uint8_8 v_uint16_16_addhn(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_convertvector((a+b)>>8,v_uint8_8);}
NI static v_uint8_8 v_uint16_16_rshrn(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_convertvector((a+8)>>4,v_uint8_8);}
NI static v_uint8_8 v_uint16_16_qxtn(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_convertvector(__builtin_elementwise_max(__builtin_elementwise_min(a,(v_uint16_16){}+255),(v_uint16_16){}+(0)),v_uint8_8);}
NI static v_int32_16 v_int16_8_xtl(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_convertvector(a,v_int32_16);}
NI static v_int32_16 v_int16_8_mull(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_convertvector(a,v_int32_16)*__builtin_convertvector(b,v_int32_16);}
NI static v_int32_16 v_int16_8_addl(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_convertvector(a,v_int32_16)+__builtin_convertvector(b,v_int32_16);}
NI static v_int32_16 v_int16_8_subl(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_convertvector(a,v_int32_16)-__builtin_convertvector(b,v_int32_16);}
NI static v_int32_16 v_int16_8_shll(v_int16_8 a,v_int16_8 b,v_int16_8 c){return __builtin_convertvector(a,v_int32_16)<<3;}
NI static v_int32_16 v_int16_16_xtl2(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,4,5,6,7),v_int32_16);}
NI static v_int32_16 v_int16_16_mull2(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,4,5,6,7),v_int32_16)*__builtin_convertvector(__builtin_shufflevector(b,b,4,5,6,7),v_int32_16);}
NI static v_int32_16 v_int16_16_addl2(v_int16_16 a,v_int16_16 b,v_int16_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,4,5,6,7),v_int32_16)+__builtin_convertvector(__builtin_shufflevector(b,b,4,5,6,7),v_int32_16);}
NI static v_int16_8 v_int32_16_xtn(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_convertvector(a,v_int16_8);}
NI static v_int16_8 v_int32_16_shrn(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_convertvector(a>>4,v_int16_8);}
NI static v_int16_8 v_int32_16_addhn(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_convertvector((a+b)>>16,v_int16_8);}
NI static v_int16_8 v_int32_16_rshrn(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_convertvector((a+8)>>4,v_int16_8);}
NI static v_int16_8 v_int32_16_qxtn(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_convertvector(__builtin_elementwise_max(__builtin_elementwise_min(a,(v_int32_16){}+32767),(v_int32_16){}+(-32768)),v_int16_8);}
NI static v_uint32_16 v_uint16_8_xtl(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_convertvector(a,v_uint32_16);}
NI static v_uint32_16 v_uint16_8_mull(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_convertvector(a,v_uint32_16)*__builtin_convertvector(b,v_uint32_16);}
NI static v_uint32_16 v_uint16_8_addl(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_convertvector(a,v_uint32_16)+__builtin_convertvector(b,v_uint32_16);}
NI static v_uint32_16 v_uint16_8_subl(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_convertvector(a,v_uint32_16)-__builtin_convertvector(b,v_uint32_16);}
NI static v_uint32_16 v_uint16_8_shll(v_uint16_8 a,v_uint16_8 b,v_uint16_8 c){return __builtin_convertvector(a,v_uint32_16)<<3;}
NI static v_uint32_16 v_uint16_16_xtl2(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,4,5,6,7),v_uint32_16);}
NI static v_uint32_16 v_uint16_16_mull2(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,4,5,6,7),v_uint32_16)*__builtin_convertvector(__builtin_shufflevector(b,b,4,5,6,7),v_uint32_16);}
NI static v_uint32_16 v_uint16_16_addl2(v_uint16_16 a,v_uint16_16 b,v_uint16_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,4,5,6,7),v_uint32_16)+__builtin_convertvector(__builtin_shufflevector(b,b,4,5,6,7),v_uint32_16);}
NI static v_uint16_8 v_uint32_16_xtn(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_convertvector(a,v_uint16_8);}
NI static v_uint16_8 v_uint32_16_shrn(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_convertvector(a>>4,v_uint16_8);}
NI static v_uint16_8 v_uint32_16_addhn(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_convertvector((a+b)>>16,v_uint16_8);}
NI static v_uint16_8 v_uint32_16_rshrn(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_convertvector((a+8)>>4,v_uint16_8);}
NI static v_uint16_8 v_uint32_16_qxtn(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_convertvector(__builtin_elementwise_max(__builtin_elementwise_min(a,(v_uint32_16){}+65535),(v_uint32_16){}+(0)),v_uint16_8);}
NI static v_int64_16 v_int32_8_xtl(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_convertvector(a,v_int64_16);}
NI static v_int64_16 v_int32_8_mull(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_convertvector(a,v_int64_16)*__builtin_convertvector(b,v_int64_16);}
NI static v_int64_16 v_int32_8_addl(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_convertvector(a,v_int64_16)+__builtin_convertvector(b,v_int64_16);}
NI static v_int64_16 v_int32_8_subl(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_convertvector(a,v_int64_16)-__builtin_convertvector(b,v_int64_16);}
NI static v_int64_16 v_int32_8_shll(v_int32_8 a,v_int32_8 b,v_int32_8 c){return __builtin_convertvector(a,v_int64_16)<<3;}
NI static v_int64_16 v_int32_16_xtl2(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,2,3),v_int64_16);}
NI static v_int64_16 v_int32_16_mull2(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,2,3),v_int64_16)*__builtin_convertvector(__builtin_shufflevector(b,b,2,3),v_int64_16);}
NI static v_int64_16 v_int32_16_addl2(v_int32_16 a,v_int32_16 b,v_int32_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,2,3),v_int64_16)+__builtin_convertvector(__builtin_shufflevector(b,b,2,3),v_int64_16);}
NI static v_int32_8 v_int64_16_xtn(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_convertvector(a,v_int32_8);}
NI static v_int32_8 v_int64_16_shrn(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_convertvector(a>>4,v_int32_8);}
NI static v_int32_8 v_int64_16_addhn(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_convertvector((a+b)>>32,v_int32_8);}
NI static v_int32_8 v_int64_16_rshrn(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_convertvector((a+8)>>4,v_int32_8);}
NI static v_int32_8 v_int64_16_qxtn(v_int64_16 a,v_int64_16 b,v_int64_16 c){return __builtin_convertvector(__builtin_elementwise_max(__builtin_elementwise_min(a,(v_int64_16){}+2147483647),(v_int64_16){}+(-2147483648)),v_int32_8);}
NI static v_uint64_16 v_uint32_8_xtl(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_convertvector(a,v_uint64_16);}
NI static v_uint64_16 v_uint32_8_mull(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_convertvector(a,v_uint64_16)*__builtin_convertvector(b,v_uint64_16);}
NI static v_uint64_16 v_uint32_8_addl(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_convertvector(a,v_uint64_16)+__builtin_convertvector(b,v_uint64_16);}
NI static v_uint64_16 v_uint32_8_subl(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_convertvector(a,v_uint64_16)-__builtin_convertvector(b,v_uint64_16);}
NI static v_uint64_16 v_uint32_8_shll(v_uint32_8 a,v_uint32_8 b,v_uint32_8 c){return __builtin_convertvector(a,v_uint64_16)<<3;}
NI static v_uint64_16 v_uint32_16_xtl2(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,2,3),v_uint64_16);}
NI static v_uint64_16 v_uint32_16_mull2(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,2,3),v_uint64_16)*__builtin_convertvector(__builtin_shufflevector(b,b,2,3),v_uint64_16);}
NI static v_uint64_16 v_uint32_16_addl2(v_uint32_16 a,v_uint32_16 b,v_uint32_16 c){return __builtin_convertvector(__builtin_shufflevector(a,a,2,3),v_uint64_16)+__builtin_convertvector(__builtin_shufflevector(b,b,2,3),v_uint64_16);}
NI static v_uint32_8 v_uint64_16_xtn(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_convertvector(a,v_uint32_8);}
NI static v_uint32_8 v_uint64_16_shrn(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_convertvector(a>>4,v_uint32_8);}
NI static v_uint32_8 v_uint64_16_addhn(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_convertvector((a+b)>>32,v_uint32_8);}
NI static v_uint32_8 v_uint64_16_rshrn(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_convertvector((a+8)>>4,v_uint32_8);}
NI static v_uint32_8 v_uint64_16_qxtn(v_uint64_16 a,v_uint64_16 b,v_uint64_16 c){return __builtin_convertvector(__builtin_elementwise_max(__builtin_elementwise_min(a,(v_uint64_16){}+4294967295),(v_uint64_16){}+(0)),v_uint32_8);}
int main(void){
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_add(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_add");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_sub(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_sub");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_mul(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_mul");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_and(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_and");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_bic(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_bic");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_orn(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_orn");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_eor(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_eor");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_bsl(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_bsl");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_bit(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_bit");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_mla(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_mla");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_mls(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_mls");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_neg(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_neg");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_not(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_not");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_eq(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_eq");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_gt(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_gt");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_ge(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_ge");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_eq0(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_eq0");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_lt0(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_lt0");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_le0(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_le0");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_gt0(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_gt0");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_tst(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_tst");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_max(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_max");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_min(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_min");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_adds(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_adds");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_subs(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_subs");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_rbit(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_rbit");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shl3(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shl3");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shr3(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shr3");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_ssra(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_ssra");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_sli(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_sli");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shlv(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shlv");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shrv(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shrv");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_addp1(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_addp1");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_sum(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_sum");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_rmax(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_rmax");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_rmin(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_rmin");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_dup(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_dup");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_ins(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_ins");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_insg(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_insg");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shr1top(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shr1top");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_hadd(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_hadd");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_abs(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_abs");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf0(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf0");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf1(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf1");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf2(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf2");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf3(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf3");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf4(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf4");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf5(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf5");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf6(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf6");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf7(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf7");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf8(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf8");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf9(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf9");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf10(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf10");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf11(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf11");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf12(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf12");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf13(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf13");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf14(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf14");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf15(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf15");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int8_8_shuf16(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shuf16");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_add(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_add");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_sub(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_sub");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_mul(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_mul");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_and(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_and");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_bic(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_bic");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_orn(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_orn");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_eor(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_eor");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_bsl(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_bsl");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_bit(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_bit");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_mla(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_mla");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_mls(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_mls");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_neg(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_neg");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_not(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_not");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_eq(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_eq");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_gt(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_gt");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_ge(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_ge");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_eq0(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_eq0");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_lt0(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_lt0");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_le0(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_le0");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_gt0(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_gt0");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_tst(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_tst");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_max(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_max");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_min(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_min");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_adds(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_adds");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_subs(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_subs");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_rbit(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_rbit");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shl3(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shl3");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shr3(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shr3");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_ssra(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_ssra");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_sli(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_sli");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shlv(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shlv");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shrv(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shrv");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_addp1(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_addp1");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_sum(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_sum");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_rmax(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_rmax");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_rmin(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_rmin");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_dup(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_dup");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_ins(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_ins");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_insg(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_insg");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shr1top(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shr1top");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_hadd(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_hadd");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_abs(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_abs");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf0(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf0");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf1(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf1");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf2(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf2");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf3(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf3");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf4(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf4");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf5(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf5");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf6(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf6");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf7(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf7");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf8(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf8");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf9(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf9");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf10(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf10");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf11(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf11");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf12(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf12");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf13(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf13");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf14(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf14");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf15(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf15");
for(int i=0;i<60;i++){fill();v_int8_16 r=v_int8_16_shuf16(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_shuf16");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_add(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_add");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_sub(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_sub");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_mul(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_mul");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_and(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_and");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_bic(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_bic");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_orn(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_orn");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_eor(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_eor");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_bsl(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_bsl");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_bit(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_bit");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_mla(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_mla");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_mls(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_mls");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_neg(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_neg");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_not(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_not");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_eq(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_eq");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_gt(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_gt");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_ge(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_ge");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_eq0(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_eq0");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_lt0(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_lt0");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_le0(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_le0");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_gt0(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_gt0");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_tst(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_tst");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_max(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_max");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_min(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_min");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_adds(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_adds");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_subs(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_subs");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_rbit(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_rbit");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shl3(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shl3");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shr3(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shr3");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_ssra(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_ssra");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_sli(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_sli");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shlv(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shlv");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shrv(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shrv");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_addp1(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_addp1");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_sum(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_sum");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_rmax(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_rmax");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_rmin(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_rmin");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_dup(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_dup");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_ins(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_ins");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_insg(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_insg");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shr1top(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shr1top");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_hadd(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_hadd");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf0(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf0");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf1(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf1");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf2(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf2");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf3(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf3");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf4(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf4");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf5(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf5");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf6(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf6");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf7(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf7");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf8(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf8");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf9(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf9");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf10(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf10");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf11(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf11");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf12(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf12");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf13(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf13");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf14(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf14");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf15(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf15");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint8_8_shuf16(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shuf16");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_add(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_add");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_sub(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_sub");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_mul(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_mul");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_and(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_and");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_bic(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_bic");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_orn(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_orn");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_eor(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_eor");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_bsl(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_bsl");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_bit(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_bit");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_mla(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_mla");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_mls(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_mls");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_neg(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_neg");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_not(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_not");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_eq(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_eq");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_gt(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_gt");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_ge(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_ge");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_eq0(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_eq0");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_lt0(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_lt0");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_le0(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_le0");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_gt0(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_gt0");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_tst(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_tst");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_max(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_max");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_min(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_min");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_adds(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_adds");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_subs(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_subs");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_rbit(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_rbit");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shl3(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shl3");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shr3(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shr3");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_ssra(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_ssra");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_sli(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_sli");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shlv(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shlv");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shrv(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shrv");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_addp1(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_addp1");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_sum(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_sum");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_rmax(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_rmax");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_rmin(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_rmin");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_dup(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_dup");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_ins(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_ins");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_insg(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_insg");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shr1top(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shr1top");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_hadd(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_hadd");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf0(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf0");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf1(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf1");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf2(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf2");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf3(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf3");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf4(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf4");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf5(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf5");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf6(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf6");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf7(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf7");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf8(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf8");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf9(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf9");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf10(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf10");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf11(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf11");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf12(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf12");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf13(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf13");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf14(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf14");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf15(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf15");
for(int i=0;i<60;i++){fill();v_uint8_16 r=v_uint8_16_shuf16(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_shuf16");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_add(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_add");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_sub(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_sub");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_mul(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_mul");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_and(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_and");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_bic(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_bic");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_orn(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_orn");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_eor(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_eor");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_bsl(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_bsl");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_bit(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_bit");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_mla(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_mla");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_mls(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_mls");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_neg(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_neg");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_not(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_not");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_eq(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_eq");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_gt(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_gt");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_ge(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_ge");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_eq0(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_eq0");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_lt0(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_lt0");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_le0(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_le0");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_gt0(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_gt0");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_tst(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_tst");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_max(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_max");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_min(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_min");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_adds(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_adds");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_subs(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_subs");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_rbit(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_rbit");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shl3(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shl3");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shr3(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shr3");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_ssra(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_ssra");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_sli(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_sli");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shlv(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shlv");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shrv(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shrv");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_addp1(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_addp1");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_sum(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_sum");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_rmax(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_rmax");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_rmin(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_rmin");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_dup(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_dup");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_ins(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_ins");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_insg(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_insg");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shr1top(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shr1top");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_hadd(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_hadd");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_abs(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_abs");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf0(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf0");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf1(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf1");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf2(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf2");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf3(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf3");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf4(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf4");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf5(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf5");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf6(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf6");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf7(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf7");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf8(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf8");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf9(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf9");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf10(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf10");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf11(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf11");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf12(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf12");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf13(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf13");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf14(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf14");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf15(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf15");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int16_8_shuf16(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shuf16");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_add(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_add");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_sub(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_sub");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_mul(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_mul");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_and(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_and");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_bic(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_bic");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_orn(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_orn");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_eor(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_eor");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_bsl(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_bsl");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_bit(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_bit");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_mla(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_mla");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_mls(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_mls");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_neg(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_neg");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_not(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_not");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_eq(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_eq");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_gt(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_gt");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_ge(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_ge");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_eq0(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_eq0");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_lt0(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_lt0");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_le0(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_le0");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_gt0(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_gt0");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_tst(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_tst");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_max(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_max");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_min(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_min");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_adds(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_adds");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_subs(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_subs");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_rbit(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_rbit");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shl3(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shl3");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shr3(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shr3");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_ssra(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_ssra");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_sli(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_sli");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shlv(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shlv");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shrv(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shrv");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_addp1(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_addp1");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_sum(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_sum");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_rmax(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_rmax");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_rmin(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_rmin");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_dup(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_dup");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_ins(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_ins");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_insg(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_insg");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shr1top(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shr1top");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_hadd(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_hadd");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_abs(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_abs");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf0(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf0");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf1(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf1");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf2(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf2");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf3(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf3");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf4(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf4");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf5(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf5");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf6(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf6");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf7(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf7");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf8(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf8");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf9(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf9");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf10(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf10");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf11(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf11");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf12(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf12");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf13(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf13");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf14(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf14");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf15(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf15");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int16_16_shuf16(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shuf16");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_add(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_add");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_sub(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_sub");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_mul(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_mul");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_and(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_and");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_bic(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_bic");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_orn(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_orn");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_eor(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_eor");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_bsl(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_bsl");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_bit(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_bit");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_mla(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_mla");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_mls(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_mls");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_neg(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_neg");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_not(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_not");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_eq(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_eq");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_gt(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_gt");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_ge(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_ge");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_eq0(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_eq0");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_lt0(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_lt0");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_le0(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_le0");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_gt0(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_gt0");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_tst(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_tst");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_max(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_max");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_min(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_min");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_adds(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_adds");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_subs(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_subs");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_rbit(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_rbit");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shl3(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shl3");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shr3(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shr3");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_ssra(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_ssra");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_sli(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_sli");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shlv(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shlv");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shrv(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shrv");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_addp1(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_addp1");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_sum(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_sum");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_rmax(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_rmax");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_rmin(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_rmin");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_dup(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_dup");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_ins(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_ins");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_insg(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_insg");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shr1top(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shr1top");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_hadd(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_hadd");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf0(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf0");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf1(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf1");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf2(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf2");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf3(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf3");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf4(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf4");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf5(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf5");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf6(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf6");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf7(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf7");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf8(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf8");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf9(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf9");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf10(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf10");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf11(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf11");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf12(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf12");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf13(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf13");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf14(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf14");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf15(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf15");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint16_8_shuf16(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shuf16");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_add(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_add");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_sub(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_sub");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_mul(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_mul");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_and(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_and");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_bic(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_bic");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_orn(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_orn");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_eor(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_eor");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_bsl(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_bsl");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_bit(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_bit");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_mla(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_mla");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_mls(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_mls");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_neg(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_neg");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_not(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_not");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_eq(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_eq");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_gt(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_gt");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_ge(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_ge");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_eq0(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_eq0");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_lt0(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_lt0");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_le0(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_le0");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_gt0(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_gt0");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_tst(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_tst");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_max(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_max");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_min(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_min");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_adds(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_adds");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_subs(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_subs");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_rbit(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_rbit");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shl3(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shl3");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shr3(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shr3");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_ssra(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_ssra");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_sli(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_sli");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shlv(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shlv");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shrv(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shrv");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_addp1(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_addp1");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_sum(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_sum");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_rmax(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_rmax");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_rmin(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_rmin");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_dup(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_dup");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_ins(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_ins");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_insg(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_insg");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shr1top(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shr1top");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_hadd(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_hadd");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf0(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf0");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf1(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf1");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf2(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf2");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf3(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf3");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf4(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf4");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf5(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf5");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf6(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf6");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf7(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf7");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf8(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf8");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf9(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf9");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf10(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf10");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf11(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf11");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf12(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf12");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf13(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf13");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf14(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf14");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf15(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf15");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint16_16_shuf16(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shuf16");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_add(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_add");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_sub(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_sub");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_mul(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_mul");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_and(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_and");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_bic(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_bic");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_orn(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_orn");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_eor(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_eor");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_bsl(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_bsl");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_bit(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_bit");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_mla(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_mla");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_mls(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_mls");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_neg(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_neg");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_not(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_not");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_eq(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_eq");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_gt(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_gt");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_ge(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_ge");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_eq0(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_eq0");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_lt0(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_lt0");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_le0(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_le0");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_gt0(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_gt0");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_tst(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_tst");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_max(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_max");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_min(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_min");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_adds(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_adds");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_subs(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_subs");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_rbit(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_rbit");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shl3(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shl3");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shr3(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shr3");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_ssra(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_ssra");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_sli(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_sli");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shlv(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shlv");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shrv(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shrv");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_addp1(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_addp1");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_sum(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_sum");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_rmax(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_rmax");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_rmin(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_rmin");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_dup(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_dup");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_ins(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_ins");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_insg(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_insg");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shr1top(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shr1top");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_hadd(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_hadd");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_abs(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_abs");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf0(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf0");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf1(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf1");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf2(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf2");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf3(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf3");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf4(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf4");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf5(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf5");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf6(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf6");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf7(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf7");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf8(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf8");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf9(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf9");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf10(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf10");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf11(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf11");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf12(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf12");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf13(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf13");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf14(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf14");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf15(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf15");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int32_8_shuf16(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shuf16");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_add(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_add");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_sub(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_sub");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_mul(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_mul");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_and(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_and");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_bic(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_bic");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_orn(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_orn");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_eor(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_eor");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_bsl(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_bsl");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_bit(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_bit");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_mla(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_mla");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_mls(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_mls");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_neg(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_neg");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_not(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_not");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_eq(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_eq");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_gt(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_gt");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_ge(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_ge");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_eq0(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_eq0");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_lt0(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_lt0");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_le0(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_le0");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_gt0(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_gt0");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_tst(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_tst");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_max(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_max");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_min(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_min");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_adds(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_adds");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_subs(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_subs");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_rbit(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_rbit");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shl3(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shl3");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shr3(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shr3");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_ssra(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_ssra");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_sli(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_sli");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shlv(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shlv");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shrv(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shrv");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_addp1(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_addp1");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_sum(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_sum");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_rmax(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_rmax");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_rmin(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_rmin");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_dup(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_dup");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_ins(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_ins");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_insg(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_insg");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shr1top(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shr1top");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_hadd(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_hadd");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_abs(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_abs");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf0(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf0");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf1(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf1");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf2(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf2");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf3(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf3");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf4(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf4");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf5(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf5");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf6(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf6");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf7(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf7");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf8(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf8");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf9(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf9");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf10(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf10");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf11(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf11");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf12(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf12");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf13(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf13");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf14(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf14");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf15(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf15");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int32_16_shuf16(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shuf16");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_add(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_add");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_sub(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_sub");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_mul(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_mul");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_and(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_and");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_bic(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_bic");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_orn(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_orn");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_eor(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_eor");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_bsl(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_bsl");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_bit(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_bit");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_mla(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_mla");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_mls(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_mls");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_neg(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_neg");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_not(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_not");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_eq(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_eq");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_gt(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_gt");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_ge(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_ge");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_eq0(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_eq0");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_lt0(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_lt0");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_le0(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_le0");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_gt0(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_gt0");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_tst(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_tst");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_max(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_max");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_min(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_min");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_adds(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_adds");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_subs(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_subs");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_rbit(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_rbit");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shl3(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shl3");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shr3(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shr3");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_ssra(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_ssra");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_sli(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_sli");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shlv(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shlv");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shrv(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shrv");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_addp1(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_addp1");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_sum(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_sum");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_rmax(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_rmax");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_rmin(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_rmin");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_dup(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_dup");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_ins(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_ins");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_insg(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_insg");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shr1top(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shr1top");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_hadd(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_hadd");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf0(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf0");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf1(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf1");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf2(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf2");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf3(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf3");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf4(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf4");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf5(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf5");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf6(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf6");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf7(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf7");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf8(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf8");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf9(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf9");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf10(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf10");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf11(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf11");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf12(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf12");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf13(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf13");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf14(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf14");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf15(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf15");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint32_8_shuf16(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shuf16");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_add(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_add");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_sub(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_sub");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_mul(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_mul");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_and(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_and");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_bic(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_bic");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_orn(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_orn");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_eor(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_eor");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_bsl(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_bsl");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_bit(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_bit");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_mla(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_mla");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_mls(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_mls");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_neg(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_neg");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_not(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_not");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_eq(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_eq");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_gt(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_gt");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_ge(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_ge");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_eq0(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_eq0");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_lt0(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_lt0");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_le0(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_le0");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_gt0(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_gt0");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_tst(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_tst");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_max(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_max");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_min(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_min");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_adds(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_adds");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_subs(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_subs");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_rbit(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_rbit");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shl3(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shl3");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shr3(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shr3");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_ssra(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_ssra");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_sli(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_sli");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shlv(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shlv");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shrv(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shrv");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_addp1(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_addp1");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_sum(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_sum");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_rmax(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_rmax");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_rmin(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_rmin");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_dup(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_dup");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_ins(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_ins");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_insg(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_insg");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shr1top(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shr1top");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_hadd(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_hadd");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf0(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf0");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf1(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf1");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf2(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf2");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf3(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf3");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf4(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf4");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf5(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf5");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf6(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf6");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf7(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf7");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf8(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf8");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf9(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf9");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf10(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf10");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf11(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf11");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf12(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf12");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf13(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf13");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf14(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf14");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf15(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf15");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint32_16_shuf16(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shuf16");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_add(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_add");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_sub(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_sub");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_mul(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_mul");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_and(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_and");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_bic(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_bic");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_orn(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_orn");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_eor(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_eor");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_bsl(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_bsl");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_bit(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_bit");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_mla(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_mla");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_mls(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_mls");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_neg(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_neg");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_not(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_not");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_eq(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_eq");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_gt(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_gt");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_ge(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_ge");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_eq0(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_eq0");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_lt0(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_lt0");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_le0(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_le0");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_gt0(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_gt0");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_tst(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_tst");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_max(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_max");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_min(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_min");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_adds(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_adds");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_subs(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_subs");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_rbit(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_rbit");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_shl3(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_shl3");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_shr3(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_shr3");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_ssra(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_ssra");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_sli(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_sli");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_shlv(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_shlv");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_shrv(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_shrv");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_addp1(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_addp1");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_sum(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_sum");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_rmax(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_rmax");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_rmin(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_rmin");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_dup(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_dup");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_ins(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_ins");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_insg(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_insg");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_shr1top(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_shr1top");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_hadd(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_hadd");
for(int i=0;i<60;i++){fill();v_int64_8 r=v_int64_8_abs(R(v_int64_8,A[0]),R(v_int64_8,A[1]),R(v_int64_8,A[2]));h(&r,sizeof r);}show("v_int64_8_abs");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_add(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_add");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_sub(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_sub");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_mul(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_mul");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_and(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_and");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_bic(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_bic");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_orn(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_orn");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_eor(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_eor");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_bsl(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_bsl");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_bit(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_bit");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_mla(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_mla");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_mls(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_mls");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_neg(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_neg");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_not(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_not");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_eq(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_eq");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_gt(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_gt");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_ge(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_ge");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_eq0(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_eq0");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_lt0(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_lt0");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_le0(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_le0");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_gt0(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_gt0");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_tst(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_tst");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_max(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_max");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_min(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_min");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_adds(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_adds");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_subs(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_subs");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_rbit(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_rbit");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shl3(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shl3");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shr3(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shr3");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_ssra(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_ssra");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_sli(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_sli");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shlv(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shlv");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shrv(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shrv");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_addp1(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_addp1");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_sum(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_sum");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_rmax(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_rmax");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_rmin(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_rmin");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_dup(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_dup");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_ins(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_ins");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_insg(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_insg");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shr1top(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shr1top");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_hadd(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_hadd");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_abs(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_abs");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf0(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf0");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf1(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf1");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf2(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf2");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf3(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf3");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf4(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf4");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf5(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf5");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf6(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf6");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf7(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf7");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf8(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf8");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf9(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf9");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf10(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf10");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf11(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf11");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf12(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf12");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf13(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf13");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf14(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf14");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf15(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf15");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int64_16_shuf16(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shuf16");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_add(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_add");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_sub(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_sub");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_mul(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_mul");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_and(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_and");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_bic(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_bic");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_orn(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_orn");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_eor(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_eor");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_bsl(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_bsl");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_bit(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_bit");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_mla(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_mla");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_mls(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_mls");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_neg(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_neg");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_not(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_not");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_eq(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_eq");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_gt(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_gt");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_ge(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_ge");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_eq0(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_eq0");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_lt0(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_lt0");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_le0(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_le0");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_gt0(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_gt0");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_tst(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_tst");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_max(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_max");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_min(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_min");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_adds(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_adds");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_subs(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_subs");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_rbit(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_rbit");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_shl3(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_shl3");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_shr3(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_shr3");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_ssra(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_ssra");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_sli(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_sli");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_shlv(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_shlv");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_shrv(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_shrv");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_addp1(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_addp1");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_sum(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_sum");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_rmax(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_rmax");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_rmin(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_rmin");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_dup(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_dup");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_ins(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_ins");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_insg(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_insg");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_shr1top(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_shr1top");
for(int i=0;i<60;i++){fill();v_uint64_8 r=v_uint64_8_hadd(R(v_uint64_8,A[0]),R(v_uint64_8,A[1]),R(v_uint64_8,A[2]));h(&r,sizeof r);}show("v_uint64_8_hadd");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_add(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_add");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_sub(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_sub");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_mul(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_mul");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_and(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_and");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_bic(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_bic");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_orn(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_orn");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_eor(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_eor");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_bsl(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_bsl");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_bit(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_bit");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_mla(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_mla");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_mls(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_mls");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_neg(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_neg");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_not(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_not");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_eq(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_eq");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_gt(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_gt");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_ge(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_ge");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_eq0(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_eq0");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_lt0(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_lt0");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_le0(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_le0");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_gt0(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_gt0");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_tst(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_tst");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_max(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_max");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_min(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_min");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_adds(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_adds");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_subs(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_subs");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_rbit(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_rbit");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shl3(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shl3");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shr3(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shr3");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_ssra(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_ssra");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_sli(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_sli");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shlv(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shlv");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shrv(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shrv");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_addp1(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_addp1");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_sum(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_sum");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_rmax(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_rmax");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_rmin(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_rmin");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_dup(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_dup");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_ins(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_ins");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_insg(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_insg");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shr1top(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shr1top");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_hadd(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_hadd");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf0(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf0");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf1(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf1");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf2(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf2");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf3(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf3");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf4(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf4");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf5(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf5");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf6(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf6");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf7(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf7");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf8(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf8");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf9(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf9");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf10(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf10");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf11(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf11");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf12(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf12");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf13(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf13");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf14(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf14");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf15(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf15");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint64_16_shuf16(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shuf16");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_fadd(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_fadd");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_fsub(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_fsub");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_fmul(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_fmul");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_feq(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_feq");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_fgt(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_fgt");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_fge(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_fge");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_flt0(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_flt0");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_fmla(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_fmla");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_fabs(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_fabs");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_floor(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_floor");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_ceil(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_ceil");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_trunc(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_trunc");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_reven(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_reven");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_cvtsi(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_cvtsi");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_cvtui(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_cvtui");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf0(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf0");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf1(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf1");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf2(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf2");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf3(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf3");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf4(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf4");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf5(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf5");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf6(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf6");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf7(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf7");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf8(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf8");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf9(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf9");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf10(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf10");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf11(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf11");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf12(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf12");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf13(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf13");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf14(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf14");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf15(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf15");
for(int i=0;i<60;i++){fill();v_float_8 r=v_float_8_shuf16(R(v_float_8,A[0]),R(v_float_8,A[1]),R(v_float_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_8_shuf16");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_fadd(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_fadd");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_fsub(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_fsub");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_fmul(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_fmul");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_feq(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_feq");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_fgt(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_fgt");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_fge(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_fge");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_flt0(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_flt0");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_fmla(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_fmla");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_fabs(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_fabs");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_floor(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_floor");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_ceil(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_ceil");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_trunc(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_trunc");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_reven(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_reven");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_cvtsi(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_cvtsi");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_cvtui(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_cvtui");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf0(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf0");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf1(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf1");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf2(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf2");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf3(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf3");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf4(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf4");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf5(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf5");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf6(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf6");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf7(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf7");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf8(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf8");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf9(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf9");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf10(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf10");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf11(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf11");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf12(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf12");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf13(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf13");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf14(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf14");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf15(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf15");
for(int i=0;i<60;i++){fill();v_float_16 r=v_float_16_shuf16(R(v_float_16,A[0]),R(v_float_16,A[1]),R(v_float_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(float);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_float_16_shuf16");
for(int i=0;i<60;i++){fill();v_double_8 r=v_double_8_fadd(R(v_double_8,A[0]),R(v_double_8,A[1]),R(v_double_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_8_fadd");
for(int i=0;i<60;i++){fill();v_double_8 r=v_double_8_fsub(R(v_double_8,A[0]),R(v_double_8,A[1]),R(v_double_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_8_fsub");
for(int i=0;i<60;i++){fill();v_double_8 r=v_double_8_fmul(R(v_double_8,A[0]),R(v_double_8,A[1]),R(v_double_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_8_fmul");
for(int i=0;i<60;i++){fill();v_double_8 r=v_double_8_feq(R(v_double_8,A[0]),R(v_double_8,A[1]),R(v_double_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_8_feq");
for(int i=0;i<60;i++){fill();v_double_8 r=v_double_8_fgt(R(v_double_8,A[0]),R(v_double_8,A[1]),R(v_double_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_8_fgt");
for(int i=0;i<60;i++){fill();v_double_8 r=v_double_8_fge(R(v_double_8,A[0]),R(v_double_8,A[1]),R(v_double_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_8_fge");
for(int i=0;i<60;i++){fill();v_double_8 r=v_double_8_flt0(R(v_double_8,A[0]),R(v_double_8,A[1]),R(v_double_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_8_flt0");
for(int i=0;i<60;i++){fill();v_double_8 r=v_double_8_fmla(R(v_double_8,A[0]),R(v_double_8,A[1]),R(v_double_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_8_fmla");
for(int i=0;i<60;i++){fill();v_double_8 r=v_double_8_fabs(R(v_double_8,A[0]),R(v_double_8,A[1]),R(v_double_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_8_fabs");
for(int i=0;i<60;i++){fill();v_double_8 r=v_double_8_floor(R(v_double_8,A[0]),R(v_double_8,A[1]),R(v_double_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_8_floor");
for(int i=0;i<60;i++){fill();v_double_8 r=v_double_8_ceil(R(v_double_8,A[0]),R(v_double_8,A[1]),R(v_double_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_8_ceil");
for(int i=0;i<60;i++){fill();v_double_8 r=v_double_8_trunc(R(v_double_8,A[0]),R(v_double_8,A[1]),R(v_double_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_8_trunc");
for(int i=0;i<60;i++){fill();v_double_8 r=v_double_8_reven(R(v_double_8,A[0]),R(v_double_8,A[1]),R(v_double_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_8_reven");
for(int i=0;i<60;i++){fill();v_double_8 r=v_double_8_cvtsi(R(v_double_8,A[0]),R(v_double_8,A[1]),R(v_double_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_8_cvtsi");
for(int i=0;i<60;i++){fill();v_double_8 r=v_double_8_cvtui(R(v_double_8,A[0]),R(v_double_8,A[1]),R(v_double_8,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_8_cvtui");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_fadd(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_fadd");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_fsub(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_fsub");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_fmul(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_fmul");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_feq(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_feq");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_fgt(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_fgt");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_fge(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_fge");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_flt0(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_flt0");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_fmla(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_fmla");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_fabs(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_fabs");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_floor(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_floor");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_ceil(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_ceil");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_trunc(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_trunc");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_reven(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_reven");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_cvtsi(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_cvtsi");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_cvtui(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_cvtui");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf0(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf0");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf1(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf1");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf2(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf2");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf3(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf3");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf4(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf4");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf5(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf5");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf6(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf6");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf7(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf7");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf8(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf8");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf9(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf9");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf10(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf10");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf11(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf11");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf12(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf12");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf13(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf13");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf14(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf14");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf15(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf15");
for(int i=0;i<60;i++){fill();v_double_16 r=v_double_16_shuf16(R(v_double_16,A[0]),R(v_double_16,A[1]),R(v_double_16,A[2]));for(unsigned k=0;k<sizeof r/sizeof(double);k++)if(r[k]!=r[k])r[k]=1;h(&r,sizeof r);}show("v_double_16_shuf16");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int8_8_xtl(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_xtl");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int8_8_mull(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_mull");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int8_8_addl(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_addl");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int8_8_subl(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_subl");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int8_8_shll(R(v_int8_8,A[0]),R(v_int8_8,A[1]),R(v_int8_8,A[2]));h(&r,sizeof r);}show("v_int8_8_shll");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int8_16_xtl2(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_xtl2");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int8_16_mull2(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_mull2");
for(int i=0;i<60;i++){fill();v_int16_16 r=v_int8_16_addl2(R(v_int8_16,A[0]),R(v_int8_16,A[1]),R(v_int8_16,A[2]));h(&r,sizeof r);}show("v_int8_16_addl2");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int16_16_xtn(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_xtn");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int16_16_shrn(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_shrn");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int16_16_addhn(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_addhn");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int16_16_rshrn(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_rshrn");
for(int i=0;i<60;i++){fill();v_int8_8 r=v_int16_16_qxtn(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_qxtn");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint8_8_xtl(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_xtl");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint8_8_mull(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_mull");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint8_8_addl(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_addl");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint8_8_subl(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_subl");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint8_8_shll(R(v_uint8_8,A[0]),R(v_uint8_8,A[1]),R(v_uint8_8,A[2]));h(&r,sizeof r);}show("v_uint8_8_shll");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint8_16_xtl2(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_xtl2");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint8_16_mull2(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_mull2");
for(int i=0;i<60;i++){fill();v_uint16_16 r=v_uint8_16_addl2(R(v_uint8_16,A[0]),R(v_uint8_16,A[1]),R(v_uint8_16,A[2]));h(&r,sizeof r);}show("v_uint8_16_addl2");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint16_16_xtn(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_xtn");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint16_16_shrn(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_shrn");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint16_16_addhn(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_addhn");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint16_16_rshrn(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_rshrn");
for(int i=0;i<60;i++){fill();v_uint8_8 r=v_uint16_16_qxtn(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_qxtn");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int16_8_xtl(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_xtl");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int16_8_mull(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_mull");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int16_8_addl(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_addl");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int16_8_subl(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_subl");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int16_8_shll(R(v_int16_8,A[0]),R(v_int16_8,A[1]),R(v_int16_8,A[2]));h(&r,sizeof r);}show("v_int16_8_shll");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int16_16_xtl2(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_xtl2");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int16_16_mull2(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_mull2");
for(int i=0;i<60;i++){fill();v_int32_16 r=v_int16_16_addl2(R(v_int16_16,A[0]),R(v_int16_16,A[1]),R(v_int16_16,A[2]));h(&r,sizeof r);}show("v_int16_16_addl2");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int32_16_xtn(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_xtn");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int32_16_shrn(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_shrn");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int32_16_addhn(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_addhn");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int32_16_rshrn(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_rshrn");
for(int i=0;i<60;i++){fill();v_int16_8 r=v_int32_16_qxtn(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_qxtn");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint16_8_xtl(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_xtl");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint16_8_mull(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_mull");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint16_8_addl(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_addl");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint16_8_subl(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_subl");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint16_8_shll(R(v_uint16_8,A[0]),R(v_uint16_8,A[1]),R(v_uint16_8,A[2]));h(&r,sizeof r);}show("v_uint16_8_shll");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint16_16_xtl2(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_xtl2");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint16_16_mull2(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_mull2");
for(int i=0;i<60;i++){fill();v_uint32_16 r=v_uint16_16_addl2(R(v_uint16_16,A[0]),R(v_uint16_16,A[1]),R(v_uint16_16,A[2]));h(&r,sizeof r);}show("v_uint16_16_addl2");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint32_16_xtn(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_xtn");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint32_16_shrn(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_shrn");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint32_16_addhn(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_addhn");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint32_16_rshrn(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_rshrn");
for(int i=0;i<60;i++){fill();v_uint16_8 r=v_uint32_16_qxtn(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_qxtn");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int32_8_xtl(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_xtl");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int32_8_mull(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_mull");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int32_8_addl(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_addl");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int32_8_subl(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_subl");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int32_8_shll(R(v_int32_8,A[0]),R(v_int32_8,A[1]),R(v_int32_8,A[2]));h(&r,sizeof r);}show("v_int32_8_shll");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int32_16_xtl2(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_xtl2");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int32_16_mull2(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_mull2");
for(int i=0;i<60;i++){fill();v_int64_16 r=v_int32_16_addl2(R(v_int32_16,A[0]),R(v_int32_16,A[1]),R(v_int32_16,A[2]));h(&r,sizeof r);}show("v_int32_16_addl2");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int64_16_xtn(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_xtn");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int64_16_shrn(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_shrn");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int64_16_addhn(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_addhn");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int64_16_rshrn(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_rshrn");
for(int i=0;i<60;i++){fill();v_int32_8 r=v_int64_16_qxtn(R(v_int64_16,A[0]),R(v_int64_16,A[1]),R(v_int64_16,A[2]));h(&r,sizeof r);}show("v_int64_16_qxtn");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint32_8_xtl(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_xtl");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint32_8_mull(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_mull");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint32_8_addl(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_addl");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint32_8_subl(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_subl");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint32_8_shll(R(v_uint32_8,A[0]),R(v_uint32_8,A[1]),R(v_uint32_8,A[2]));h(&r,sizeof r);}show("v_uint32_8_shll");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint32_16_xtl2(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_xtl2");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint32_16_mull2(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_mull2");
for(int i=0;i<60;i++){fill();v_uint64_16 r=v_uint32_16_addl2(R(v_uint32_16,A[0]),R(v_uint32_16,A[1]),R(v_uint32_16,A[2]));h(&r,sizeof r);}show("v_uint32_16_addl2");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint64_16_xtn(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_xtn");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint64_16_shrn(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_shrn");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint64_16_addhn(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_addhn");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint64_16_rshrn(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_rshrn");
for(int i=0;i<60;i++){fill();v_uint32_8 r=v_uint64_16_qxtn(R(v_uint64_16,A[0]),R(v_uint64_16,A[1]),R(v_uint64_16,A[2]));h(&r,sizeof r);}show("v_uint64_16_qxtn");
return 0;}

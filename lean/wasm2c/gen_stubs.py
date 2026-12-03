import re,sys
h=open(sys.argv[1]).read()
out=['#include <stdio.h>','#include <stdlib.h>','#include "lean.h"']
for m in re.finditer(r'^(void|u32|u64) (w2c_wasi\w+)\((struct \w+\*)([^)]*)\);',h,re.M):
    ret,name,st,args=m.groups()
    params=[st+' h']+[f'{t.strip()} a{i}' for i,t in enumerate(a for a in args.split(',') if a.strip())]
    out.append(f'__attribute__((weak)) {ret} {name}({", ".join(params)}) {{ fprintf(stderr,"unimplemented import: {name}\\n"); abort(); }}')
m=re.search(r'void wasm2c_lean_instantiate\(w2c_lean\*, ([^;]*)\);',h)
types=[t.strip() for t in m.group(1).split(',')]
out.append('void instantiate_all(w2c_lean* i, void* host) { wasm2c_lean_instantiate(i, '+', '.join(f'({t})host' for t in types)+'); }')
open(sys.argv[2],'w').write('\n'.join(out)+'\n')

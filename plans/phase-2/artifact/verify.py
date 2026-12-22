import json
v=json.load(open("result.json"))
assert v['total']=='2 seats · $40'
assert v['isolated'] and v['origin']=='null' and v['rtc']==v['host']=='undefined'
assert v['blocked']=='connect-src' and v['fetch']=='denied'
assert v['click']['selector']==v['hover']['selector']=='#add'
assert v['click']['box']['width']==272 and v['hover']['box']['width']==142
assert round(v['580']['left']-v['320']['left'])==65 and v['height']==162
print('OK')

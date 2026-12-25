from PIL import Image,ImageDraw,ImageFont
import random,math
random.seed(31)
def sky(colors):
 im=Image.new('RGB',(900,1200));d=ImageDraw.Draw(im)
 for y in range(1200):
  i,t=divmod(y*(len(colors)-1)/1200,1)
  d.line((0,y,900,y),tuple(int(a+(b-a)*t) for a,b in zip(colors[int(i)],colors[int(i)+1])))
 return im,d
gold='#ffe4b2'
def star(x,y,r):
 d.polygon([(x+math.cos(i*math.pi/4)*r*(.2 if i%2 else .8),y+math.sin(i*math.pi/4)*r*(.2 if i%2 else 1.25)) for i in range(8)],gold)
def frame():
 for b in (24,35):d.rounded_rectangle((b,b,900-b,1200-b),32,outline=gold,width=2)
 for x in (65,835):
  for y in (70,1130):star(x,y,21)
im,d=sky([(17,20,60),(88,82,154),(255,169,150),(255,222,167),(50,47,105)])
for _ in range(270):star(random.randrange(900),random.randrange(790),random.choice([1,2,3,7]))
for r in (290,302,385):d.ellipse((450-r,435-r,450+r,435+r),outline=gold,width=2)
d.ellipse((270,255,630,615),'#fff2cd')
for i in range(5):
 points=[(x,655+i*95+98*math.sin(x/202+i*2)+31*math.sin(x/52+i)+random.randrange(13)) for x in range(0,904,4)]
 d.polygon(points+[(900,1200),(0,1200)],['#bf7995','#925b92','#593e7c','#30295d','#151837'][i])
star(450,144,36);frame()
d.text((450,1090),'L  U  N  A',font=ImageFont.truetype('DejaVuSerif.ttf',46),anchor='mm',fill=gold)
im.save('res/drawable/luna.png')
im,d=sky([(17,20,60),(88,82,154),(22,18,57)])
for i in range(16):
 a=i*math.pi/8
 x,y=450+145*math.cos(a),600+145*math.sin(a)
 d.ellipse((x-181,y-181,x+181,y+181),outline=gold,width=2)
star(450,600,94);frame();im.save('res/drawable/reverse.png')
im.crop((0,150,900,1050)).resize((192,192)).save('res/drawable/icon.png')

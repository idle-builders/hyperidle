media.config={iceServers:[]};
const context=new AudioContext();
const tone=context.createOscillator();
media.capture=async()=>{
  const out=context.createMediaStreamDestination();
  tone.frequency.value=FREQ;
  tone.connect(out);
  tone.start();
  await context.resume();
  return out.stream;
};
// The meters are read by the sound's own clock, every tenth of a second of it: WebKit runs a timer
// of a page nobody sees about once a second, too seldom to say whether the sound went on.
const ticking=context.audioWorklet.addModule(URL.createObjectURL(new Blob([`registerProcessor("tick",class extends AudioWorkletProcessor{
  constructor(){super();this.left=0}
  process(){if((this.left-=128)<=0){this.left+=sampleRate/10;this.port.postMessage(0)}return true}
})`],{type:"text/javascript"})));
// The sound is played as in a real call, too quietly to hear: WebKit brings the other side's sound
// in only while an element plays it, and a meter alone hears pieces of it.
const play=HTMLMediaElement.prototype.play;
HTMLMediaElement.prototype.play=function(){this.volume=.001;return play.call(this)};
const speaker=media.play;
media.play=stream=>{
  const end=speaker(stream);
  const source=context.createMediaStreamSource(stream);
  const meter=context.createAnalyser();
  meter.fftSize=8192;
  meter.smoothingTimeConstant=0;
  source.connect(meter);
  const bins=new Float32Array(meter.frequencyBinCount);
  let stopped=false,tick;
  const read=()=>{
    meter.getFloatFrequencyData(bins);
    const peak=Math.max(...bins);
    report({type:"tone",hz:peak < -60?0:bins.indexOf(peak)*context.sampleRate/meter.fftSize});
  };
  ticking.then(()=>{
    if(stopped)return;
    tick=new AudioWorkletNode(context,"tick",{numberOfOutputs:0});
    tick.port.onmessage=read;
    source.connect(tick);
  });
  return ()=>{stopped=true;if(tick)tick.port.onmessage=null;source.disconnect();end()};
};
media.cleanup=()=>{try{tone.stop()}catch{}context.close().catch(()=>{})};

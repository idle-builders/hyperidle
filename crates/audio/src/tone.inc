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
media.play=stream=>{
  const source=context.createMediaStreamSource(stream);
  const meter=context.createAnalyser();
  meter.fftSize=8192;
  meter.smoothingTimeConstant=0;
  source.connect(meter);
  const bins=new Float32Array(meter.frequencyBinCount);
  const timer=setInterval(()=>{
    meter.getFloatFrequencyData(bins);
    const peak=Math.max(...bins);
    report({type:"tone",hz:peak < -60?0:bins.indexOf(peak)*context.sampleRate/meter.fftSize});
  },100);
  return ()=>{clearInterval(timer);source.disconnect()};
};
media.cleanup=()=>{try{tone.stop()}catch{}context.close().catch(()=>{})};

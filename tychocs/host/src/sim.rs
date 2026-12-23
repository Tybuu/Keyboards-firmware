use core::{cell::RefCell, ptr::null_mut};
use std::{collections::vec_deque::VecDeque, rc::Rc};

use crate::radio::{
    BUFFER_SIZE, Packet, PacketChannel, RadioDriver, RadioInterruptState, RadioTrigger, TimerDriver,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TestRadioState {
    Disabled,
    Tx,
    Rx,
}

#[derive(Debug)]
pub struct TestRadioDriver {
    pub cur_packet: *mut u8,
    pub state: TestRadioState,
    pub rx_match: u8,
}

impl TestRadioDriver {
    pub const fn new() -> Self {
        Self {
            cur_packet: null_mut(),
            state: TestRadioState::Disabled,
            rx_match: 0,
        }
    }

    pub fn get_packet(&self) -> Packet {
        let mut packet = Packet::default();
        unsafe {
            for i in 0..BUFFER_SIZE {
                packet.buffer[i] = *self.cur_packet.offset(i.cast_signed());
            }
        }
        packet
    }

    pub fn write_packet(&mut self, packet: Packet) {
        unsafe {
            for i in 0..BUFFER_SIZE {
                *self.cur_packet.offset(i.cast_signed()) = packet.buffer[i];
            }
        }
    }
}

impl RadioDriver for TestRadioDriver {
    const DEFAULT: Self = Self::new();
    fn is_disabled(&self) -> bool {
        self.state == TestRadioState::Disabled
    }

    fn disable(&mut self) {
        self.state = TestRadioState::Disabled;
    }

    fn set_packet(&mut self, packet: &mut crate::radio::Packet) {
        self.cur_packet = packet.buffer.as_mut_ptr()
    }

    fn crc_ok(&self) -> bool {
        true
    }

    fn start_tx(&mut self) {
        assert!(!self.cur_packet.is_null());
        self.state = TestRadioState::Tx;
    }

    fn start_rx(&mut self) {
        assert!(!self.cur_packet.is_null());
        self.state = TestRadioState::Rx;
    }

    fn rx_match(&self) -> u8 {
        self.rx_match
    }
}

#[derive(Debug)]
pub struct TestTimerDriver {
    pub global_time: Option<Rc<RefCell<u32>>>,
    start_time: Option<u32>,
    duration: u32,
}

impl TestTimerDriver {
    pub const fn new() -> Self {
        Self {
            global_time: None,
            start_time: None,
            duration: 10,
        }
    }
}

impl Default for TestTimerDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl TimerDriver for TestTimerDriver {
    const DEFAULT: Self = Self::new();
    fn start_timer(&mut self) {
        assert!(self.global_time.is_some());
        self.start_time = self.global_time.as_ref().map(|x| *x.borrow());
    }

    fn stop_timer(&mut self) {
        self.start_time = None
    }

    fn clear_timer(&mut self) {
        self.start_time = None;
        self.duration = 0;
    }

    fn set_timer_duration(&mut self, time_us: u32) {
        self.duration = time_us;
    }

    fn timer_finished(&self) -> bool {
        let global_time = *self
            .global_time
            .as_ref()
            .expect("Global time not initialized!")
            .borrow();
        if let Some(start_time) = self.start_time {
            global_time >= start_time + self.duration
        } else {
            false
        }
    }
}

#[derive(Debug)]
pub struct TestChannel {
    pub packet_channel: RefCell<VecDeque<Packet>>,
    pub tx_done: RefCell<VecDeque<()>>,
}

impl TestChannel {
    pub const fn new() -> Self {
        Self {
            packet_channel: RefCell::new(VecDeque::new()),
            tx_done: RefCell::new(VecDeque::new()),
        }
    }
}

impl Default for TestChannel {
    fn default() -> Self {
        Self::new()
    }
}

impl PacketChannel for TestChannel {
    const DEFAULT: Self = Self::new();

    fn send_packet(&self, packet: &Packet) {
        self.packet_channel.borrow_mut().push_back(*packet);
    }

    fn packet_tx_finished(&self) {
        self.tx_done.borrow_mut().push_back(());
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct TestMessage {
    packet: Packet,
    timestamp: u32,
    duration: u32,
    tx_id: usize,
    rx_id: usize,
}

impl TestMessage {
    pub fn deadline(&self) -> u32 {
        self.timestamp + self.duration
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct MessageInfo {
    packet: Packet,
    tx_id: usize,
    rx_id: usize,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum RadioEventData {
    MessageInAir(TestMessage),
    // MessageReceived is the hardware perihpheral receiving the packet,
    // PacketRx is when the RadioInterruptState actually decides to foward
    // the packet to the client (i.e when packet isn't a duplicate)
    MessageReceived(MessageInfo),
    PacketRx(MessageInfo),
    TxDone(usize),
    TimerInterrupt(usize),
    None,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct RadioEvent {
    timestamp: u32,
    event: RadioEventData,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum RadioTickOutput {
    TxPacket(Packet),
    TimerFired,
    RxPacket(Packet),
    TxFinished,
    None,
}

#[derive(Debug, Default)]
pub struct TestRadio {
    radio: RadioInterruptState<TestRadioDriver, TestTimerDriver, TestChannel>,
    rx_queue: VecDeque<(Packet, u8)>,
    airtime_duration: Vec<u32>,
    i: usize,
}
impl TestRadio {
    pub const fn new() -> Self {
        Self {
            radio: RadioInterruptState::new(),
            rx_queue: VecDeque::new(),
            airtime_duration: Vec::new(),
            i: 0,
        }
    }

    pub fn get_current_airtime(&mut self) -> u32 {
        let res = self.airtime_duration[self.i];
        self.i = (self.i + 1) % self.airtime_duration.len();
        res
    }

    pub fn handle_tick(&mut self) -> RadioTickOutput {
        match self.radio.radio.state {
            TestRadioState::Disabled => RadioTickOutput::None,
            TestRadioState::Tx => {
                let packet = self.radio.radio.get_packet();
                self.radio.radio.disable();
                self.radio.step(RadioTrigger::Radio);
                RadioTickOutput::TxPacket(packet)
            }
            TestRadioState::Rx => {
                if let Some((packet, rx_match)) = self.rx_queue.pop_front() {
                    self.radio.radio.rx_match = rx_match;
                    self.radio.radio.write_packet(packet);
                    self.radio.radio.disable();
                    self.radio.step(RadioTrigger::Radio);
                    RadioTickOutput::None
                } else if self.radio.timer.timer_finished() {
                    self.rx_queue.clear();
                    self.radio.step(RadioTrigger::Timer);
                    RadioTickOutput::TimerFired
                } else {
                    RadioTickOutput::None
                }
            }
        }
    }

    pub fn handle_channels(&mut self) -> RadioTickOutput {
        if let Some(packet) = self.radio.chan.packet_channel.borrow_mut().pop_front() {
            RadioTickOutput::RxPacket(packet)
        } else if self.radio.chan.tx_done.borrow_mut().pop_front().is_some() {
            RadioTickOutput::TxFinished
        } else {
            RadioTickOutput::None
        }
    }
}

#[derive(Debug)]
pub struct SimulationState<const N: usize> {
    ticks: Rc<RefCell<u32>>,
    messages_in_air: Vec<TestMessage>,
    radios: [TestRadio; N],
    history: Vec<RadioEvent>,
}

impl<const N: usize> SimulationState<N> {
    pub fn new() -> Self {
        let ticks = Rc::new(RefCell::new(0));
        Self {
            ticks: ticks.clone(),
            messages_in_air: Vec::new(),
            radios: core::array::from_fn(|_| {
                let mut x = TestRadio::new();
                x.radio.timer.global_time = Some(ticks.clone());
                x
            }),
            history: Vec::new(),
        }
    }

    pub fn print_history(&self) {
        for (i, event) in self.history.iter().enumerate() {
            println!("Event: {} | Data: {:?}", i, event);
        }
    }

    pub fn add_event(&mut self, event: RadioEventData) {
        let event = RadioEvent {
            timestamp: *self.ticks.borrow(),
            event,
        };
        self.history.push(event);
    }

    pub fn tick(&mut self, n: usize) {
        for _ in 0..n {
            let mut marked = vec![];
            for i in 0..self.messages_in_air.len() {
                let m = self.messages_in_air[i];
                assert_eq!(self.radios[m.rx_id].radio.radio.state, TestRadioState::Rx,);
                marked.push(i);
                self.add_event(RadioEventData::MessageReceived(MessageInfo {
                    packet: m.packet,
                    tx_id: m.tx_id,
                    rx_id: m.rx_id,
                }));
                self.radios[m.rx_id]
                    .rx_queue
                    .push_back((m.packet, m.tx_id as u8));
            }
            for i in marked {
                self.messages_in_air.swap_remove(i);
            }

            for i in 0..N {
                let rad = &mut self.radios[i];
                match rad.handle_tick() {
                    RadioTickOutput::TxPacket(packet) => {
                        let message = TestMessage {
                            packet,
                            timestamp: *self.ticks.as_ref().borrow(),
                            duration: rad.get_current_airtime(),
                            tx_id: i,
                            rx_id: packet.rx_addr() as usize,
                        };
                        self.add_event(RadioEventData::MessageInAir(message));
                        self.messages_in_air.push(message);
                    }
                    RadioTickOutput::TimerFired => {
                        self.add_event(RadioEventData::TimerInterrupt(i));
                    }
                    RadioTickOutput::RxPacket(_) => {
                        panic!("RxPacket should not be outputted from a tick!")
                    }
                    RadioTickOutput::TxFinished => {
                        panic!("TxFinished should not be outputted from a tick!")
                    }
                    RadioTickOutput::None => {}
                }
            }

            for i in 0..N {
                let rad = &mut self.radios[i];
                match rad.handle_channels() {
                    RadioTickOutput::TxPacket(_) => {
                        panic!("TxPacket should not be outputted from a channel!")
                    }
                    RadioTickOutput::TimerFired => {
                        panic!("TimerFired should be outputted from a channel!")
                    }
                    RadioTickOutput::RxPacket(packet) => {
                        self.add_event(RadioEventData::PacketRx(MessageInfo {
                            packet,
                            tx_id: packet.addr as usize,
                            rx_id: packet.rx_addr() as usize,
                        }));
                    }
                    RadioTickOutput::TxFinished => {
                        self.add_event(RadioEventData::TxDone(i));
                    }
                    RadioTickOutput::None => {}
                }
            }

            *self.ticks.borrow_mut() += 1;
        }
    }
}

mod tests {
    use crate::radio::PacketType;

    use super::*;

    fn create_ack_packet(id: u8, rx_addr: u8, tx_addr: u8) -> Packet {
        let mut packet = Packet::default();
        packet.set_len(1);
        packet.set_rx_addr(rx_addr);
        packet.set_id(id);
        packet.set_type(PacketType::Ack);
        packet.addr = tx_addr;
        packet
    }
    fn create_data_packet(id: u8, rx_addr: u8, tx_addr: u8, data: &[u8]) -> Packet {
        let mut packet = Packet::default();
        packet.addr = tx_addr;
        packet.copy_from_slice(data);
        packet.set_rx_addr(rx_addr);
        packet.set_id(id);
        packet.set_type(PacketType::Data);
        packet
    }

    #[test]
    pub fn test_simple() {
        let mut sim_state = SimulationState::<2>::new();
        sim_state.radios[0].airtime_duration = vec![1];
        sim_state.radios[1].airtime_duration = vec![1];

        let packet = create_data_packet(0, 1, 0, &[1, 2, 3]);

        sim_state.radios[1].radio.start_radio_rx();
        sim_state.radios[0].radio.start_radio_tx(&packet);
        sim_state.tick(10);
        sim_state.print_history();
    }
}

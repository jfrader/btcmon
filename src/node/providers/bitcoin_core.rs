// node/providers/bitcoin_core.rs

use anyhow::Result;
use async_trait::async_trait;
// use bitcoin::consensus::deserialize;
// use bitcoin::BlockHash;
// use std::str::FromStr;
use bitcoincore_rpc::{json::GetBlockchainInfoResult, RpcApi};
use bitcoincore_zmq::subscribe_async_monitor_stream::MessageStream;
use bitcoincore_zmq::{subscribe_async_wait_handshake, SocketEvent, SocketMessage};
use futures::StreamExt;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;
use tokio::time;
use tokio::time::Instant;

use crate::app::AppThread;
use crate::config::{AppConfig, BitcoinCoreSettings};
use crate::event::Event;
use crate::node::widgets::BlockedParagraph;
use crate::node::{NodeProvider, NodeState, NodeStatus};
use crate::widget::{DynamicNodeStatefulWidget, DynamicState};

#[derive(Clone)]
pub struct BitcoinCore {
    rpc_client: Arc<bitcoincore_rpc::Client>,
    zmq_url: Option<String>,
    host: String,
}

#[derive(Clone, Debug, Default)]
pub struct BitcoinCoreWidgetState {
    pub title: String,
    pub headers: u64,
    pub last_hash: String,
    pub chain: String,
    pub peers: u64,
    pub mempool_tx: u64,
    pub size_on_disk: u64,
    pub verification_progress: f64,
    pub pruned: bool,
}

impl DynamicState for BitcoinCoreWidgetState {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn clone_box(&self) -> Box<dyn DynamicState> {
        Box::new(self.clone())
    }
}

pub struct BitcoinCoreWidget;

impl DynamicNodeStatefulWidget for BitcoinCoreWidget {
    fn render(
        &self,
        area: Rect,
        buf: &mut Buffer,
        node_state: &mut NodeState,
        _config: &AppConfig,
    ) {
        let mut default = BitcoinCoreWidgetState::default();
        let state = node_state
            .widget_state
            .as_any_mut()
            .downcast_mut::<BitcoinCoreWidgetState>()
            .unwrap_or(&mut default);

        let block_height = match node_state.status {
            NodeStatus::Synchronizing => Line::from(vec![
                Span::raw("Height: "),
                Span::styled(
                    crate::format::commas(node_state.height),
                    Style::new().fg(Color::White),
                ),
                Span::raw("/"),
                Span::styled(
                    crate::format::commas(state.headers),
                    Style::new().fg(Color::Blue),
                ),
            ]),
            _ => Line::from(vec![
                Span::raw("Height: "),
                Span::styled(
                    crate::format::commas(node_state.height),
                    Style::new().fg(Color::White),
                ),
            ]),
        };

        let sync_pct = (state.verification_progress * 100.0).clamp(0.0, 100.0);
        let network = if state.peers == 0 {
            crate::format::chain_label(&state.chain).to_string()
        } else {
            format!(
                "{} · {} peers",
                crate::format::chain_label(&state.chain),
                crate::format::commas(state.peers)
            )
        };
        let mut lines = vec![
            block_height,
            Line::from(vec![
                Span::raw("Tip: "),
                Span::styled(
                    crate::format::short_hash(&state.last_hash),
                    Style::new().fg(Color::White),
                ),
            ]),
            Line::from(vec![
                Span::raw("Network: "),
                Span::styled(network, Style::new().fg(Color::White)),
            ]),
            Line::from(vec![
                Span::raw("Mempool: "),
                Span::styled(
                    format!("{} tx", crate::format::commas(state.mempool_tx)),
                    Style::new().fg(Color::White),
                ),
            ]),
            Line::from(vec![
                Span::raw("Disk: "),
                Span::styled(
                    crate::format::bytes_compact(state.size_on_disk),
                    Style::new().fg(Color::White),
                ),
            ]),
            Line::from(vec![
                Span::raw("Sync: "),
                Span::styled(
                    if state.pruned {
                        format!("{sync_pct:.0}% · pruned")
                    } else {
                        format!("{sync_pct:.0}%")
                    },
                    Style::new().fg(Color::White),
                ),
            ]),
        ];
        if node_state.status == NodeStatus::Synchronizing {
            lines.insert(
                1,
                Line::from(vec![
                    Span::raw("Headers: "),
                    Span::styled(
                        crate::format::commas(state.headers),
                        Style::new().fg(Color::Blue),
                    ),
                ]),
            );
        }

        let widget = BlockedParagraph::new(&state.title, node_state.status, lines);
        widget.render(area, buf);
    }
}

impl BitcoinCore {
    pub fn new(settings: &BitcoinCoreSettings) -> Self {
        let rpc = bitcoincore_rpc::Client::new(
            &format!("{}:{}", settings.host, settings.rpc_port),
            bitcoincore_rpc::Auth::UserPass(
                settings.rpc_user.clone(),
                settings.rpc_password.clone(),
            ),
        )
        .unwrap();

        let zmq_url: Option<String> = if settings.host.is_empty() {
            None
        } else {
            Some(format!("tcp://{}:{}", settings.host, settings.zmq_port))
        };

        Self {
            rpc_client: Arc::new(rpc),
            zmq_url,
            host: settings.host.clone(),
        }
    }

    // fn get_op_return_data(&self, block_hash: &str) -> Result<String> {
    //     let block_hex = self
    //         .rpc_client
    //         .get_block_hex(&BlockHash::from_str(block_hash)?)?;
    //     let block_bytes = hex::decode(&block_hex)?;
    //     let block: bitcoin::Block = deserialize(&block_bytes)?;

    //     let mut op_returns = Vec::new();

    //     for tx in block.txdata {
    //         for (_index, output) in tx.output.iter().enumerate() {
    //             if output.script_pubkey.is_op_return() {
    //                 if let Some(bytes) = output.script_pubkey.as_bytes().get(1..) {
    //                     if let Ok(text) = String::from_utf8(bytes.to_vec()) {
    //                         if !text.is_empty() {
    //                             op_returns.push(text);
    //                         }
    //                     }
    //                 }
    //             }
    //         }
    //     }

    //     Ok(if op_returns.is_empty() {
    //         "".to_string()
    //     } else {
    //         op_returns.join(" | ")
    //     })
    // }

    async fn get_blockchain_info(
        &mut self,
        sender: UnboundedSender<Event>,
        index: usize,
    ) -> Result<GetBlockchainInfoResult> {
        match self.rpc_client.get_blockchain_info() {
            Ok(blockchain_info) => {
                let peers = self
                    .rpc_client
                    .get_network_info()
                    .map(|info| info.connections as u64)
                    .ok();
                let mempool_tx = self
                    .rpc_client
                    .get_mempool_info()
                    .map(|info| info.size as u64)
                    .ok();
                let _ = sender.send(Event::NodeUpdate(
                    index,
                    Arc::new(move |mut state| {
                        if state.services.get("ZMQ") != Some(&NodeStatus::Online)
                            && state.height > 0
                            && state.height < blockchain_info.blocks
                        {
                            state.last_hash_instant = Some(Instant::now());
                        }

                        let new_status = if blockchain_info.blocks < blockchain_info.headers {
                            NodeStatus::Synchronizing
                        } else {
                            NodeStatus::Online
                        };

                        state.status = new_status;
                        state.message = "".to_string();
                        state.height = blockchain_info.blocks;

                        *state
                            .services
                            .entry("RPC".to_string())
                            .or_insert(NodeStatus::Online) = NodeStatus::Online;

                        let previous = state
                            .widget_state
                            .as_any()
                            .downcast_ref::<BitcoinCoreWidgetState>()
                            .cloned();
                        let title = previous
                            .as_ref()
                            .map(|ws| ws.title.clone())
                            .filter(|title| !title.is_empty())
                            .unwrap_or_else(|| "Bitcoin Core".to_string());

                        state.widget_state = Box::new(BitcoinCoreWidgetState {
                            title,
                            headers: blockchain_info.headers,
                            last_hash: blockchain_info.best_block_hash.to_string(),
                            chain: blockchain_info.chain.to_string(),
                            peers: peers
                                .or_else(|| previous.as_ref().map(|s| s.peers))
                                .unwrap_or(0),
                            mempool_tx: mempool_tx
                                .or_else(|| previous.as_ref().map(|s| s.mempool_tx))
                                .unwrap_or(0),
                            size_on_disk: blockchain_info.size_on_disk,
                            verification_progress: blockchain_info.verification_progress,
                            pruned: blockchain_info.pruned,
                        });

                        state
                    }),
                ));

                Ok(blockchain_info)
            }
            Err(error) => {
                let message = format!("RPC: {error}");
                let _ = sender.send(Event::NodeUpdate(
                    index,
                    Arc::new(move |state| rpc_failure(state, message.clone())),
                ));
                Err(error.into())
            }
        }
    }

    fn spawn_zmq_listener(
        &self,
        thread: &AppThread,
        mut stream: MessageStream,
        index: usize,
    ) -> tokio::task::JoinHandle<()> {
        let token = thread.token.clone();
        let sender = thread.sender.clone();

        let _ = sender.send(Event::NodeUpdate(
            index,
            Arc::new(|mut state| {
                *state
                    .services
                    .entry("ZMQ".to_string())
                    .or_insert(NodeStatus::Online) = NodeStatus::Online;

                state
            }),
        ));

        thread.tracker.spawn(async move {
            loop {
                let recv = tokio::select! {
                    r = stream.next() => r,
                    _ = token.cancelled() => None
                };

                if let Some(ref msg) = recv {
                    match msg {
                        Ok(SocketMessage::Message(bitcoincore_zmq::Message::HashBlock(
                            hash,
                            _,
                        ))) => {
                            let hash = hash.to_string();

                            let _ = sender.send(Event::NodeUpdate(
                                index,
                                Arc::new(move |mut state| {
                                    let widget_state = state
                                        .widget_state
                                        .as_any()
                                        .downcast_ref::<BitcoinCoreWidgetState>()
                                        .unwrap();
                                    if widget_state.last_hash != hash {
                                        state.height += 1;
                                        let mut next = widget_state.clone();
                                        next.last_hash = hash.clone();
                                        state.widget_state = Box::new(next);
                                    }

                                    state.last_hash_instant = Some(Instant::now());
                                    state
                                }),
                            ));
                        }
                        Ok(SocketMessage::Message(_)) => {}
                        Ok(SocketMessage::Event(event)) => match event.event {
                            SocketEvent::Disconnected { .. } => {
                                let _ = sender.send(Event::NodeUpdate(
                                    index,
                                    Arc::new(|mut state| {
                                        *state
                                            .services
                                            .entry("ZMQ".to_string())
                                            .or_insert(NodeStatus::Offline) = NodeStatus::Offline;

                                        state
                                    }),
                                ));
                            }
                            SocketEvent::HandshakeSucceeded => {
                                let _ = sender.send(Event::NodeUpdate(
                                    index,
                                    Arc::new(|mut state| {
                                        *state
                                            .services
                                            .entry("ZMQ".to_string())
                                            .or_insert(NodeStatus::Online) = NodeStatus::Online;

                                        state
                                    }),
                                ));
                            }
                            _ => {}
                        },
                        Err(_) => {
                            break;
                        }
                    }
                } else {
                    break;
                }
            }

            let _ = sender.send(Event::NodeUpdate(
                index,
                Arc::new(|mut state| {
                    *state
                        .services
                        .entry("ZMQ".to_string())
                        .or_insert(NodeStatus::Offline) = NodeStatus::Offline;

                    state
                }),
            ));
        })
    }

    async fn subscribe(
        &mut self,
        thread: &AppThread,
        zmq_url: &str,
        index: usize,
    ) -> Result<tokio::task::JoinHandle<()>> {
        let urls = [zmq_url];

        let sender = thread.sender.clone();

        let _ = sender.send(Event::NodeUpdate(
            index,
            Arc::new(|mut state| {
                *state
                    .services
                    .entry("ZMQ".to_string())
                    .or_insert(NodeStatus::Connecting) = NodeStatus::Connecting;

                state
            }),
        ));

        let select = tokio::select! {
            r = tokio::time::timeout(
                tokio::time::Duration::from_millis(5000),
                subscribe_async_wait_handshake(&urls),
            ) => r.ok(),
            _ = thread.token.cancelled() => None
        };

        let stream = match select {
            Some(Ok(stream)) => stream,
            _ => {
                return Err(anyhow::Error::msg("Failed to subscribe to ZMQ"));
            }
        };

        Ok(self.spawn_zmq_listener(thread, stream, index))
    }

    async fn try_subscribe(
        &mut self,
        thread: &AppThread,
        index: usize,
    ) -> Option<Result<tokio::task::JoinHandle<()>>> {
        if let Some(url) = self.zmq_url.clone() {
            return Some(self.subscribe(thread, &url, index).await);
        };

        None
    }
}

fn rpc_failure(mut state: NodeState, message: String) -> NodeState {
    state.status = NodeStatus::Offline;
    state.message = message;
    state
        .services
        .insert("RPC".to_string(), NodeStatus::Offline);
    state
}

#[async_trait]
impl NodeProvider for BitcoinCore {
    async fn init(&mut self, thread: AppThread, index: usize) -> Result<()> {
        let check_interval = time::Duration::from_millis(15 * 1000);

        let host = self.host.clone();

        let _ = thread.sender.send(Event::NodeUpdate(
            index,
            Arc::new(move |mut state| {
                state.host = host.clone();
                state.message = "Initializing Bitcoin Core...".to_string();
                state.widget_state = Box::new(BitcoinCoreWidgetState {
                    title: format!("Bitcoin Core ({host})"),
                    ..BitcoinCoreWidgetState::default()
                });
                state
                    .services
                    .insert("RPC".to_string(), NodeStatus::Offline);
                state
                    .services
                    .insert("ZMQ".to_string(), NodeStatus::Offline);
                state.status = NodeStatus::Connecting;
                state
            }),
        ));

        let _ = self.get_blockchain_info(thread.sender.clone(), index).await;

        let mut sub_handlers = self.try_subscribe(&thread, index).await;

        loop {
            if thread.token.is_cancelled() {
                break;
            }

            if let Some(Ok(handler)) = &sub_handlers {
                if handler.is_finished() {
                    sub_handlers = self.try_subscribe(&thread, index).await;
                }
            } else if let Some(Err(_)) = &sub_handlers {
                sub_handlers = self.try_subscribe(&thread, index).await;
            }

            let _ = self.get_blockchain_info(thread.sender.clone(), index).await;

            tokio::time::sleep(check_interval).await;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::rpc_failure;
    use crate::node::{NodeState, NodeStatus};

    #[test]
    fn rpc_failure_marks_the_node_and_service_offline() {
        let mut state = NodeState::new();
        state.status = NodeStatus::Online;
        state.services.insert("RPC".to_string(), NodeStatus::Online);
        state.message = "Initializing Bitcoin Core...".to_string();

        let state = rpc_failure(state, "RPC: HTTP 401".to_string());

        assert_eq!(state.status, NodeStatus::Offline);
        assert_eq!(state.services.get("RPC"), Some(&NodeStatus::Offline));
        assert_eq!(state.message, "RPC: HTTP 401");
    }
}
